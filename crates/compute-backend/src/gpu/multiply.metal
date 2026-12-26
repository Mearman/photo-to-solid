//:simd-group
#include <metal_stdlib>
#include <metal_simdgroup_matrix>
using namespace metal;

// One SIMD group of 32 threads computes a block of 8 rows and 8 columns. Every thread fills two numbers of each source block, and what lies beyond a matrix is 0.
kernel void multiply(constant uint* p [[buffer(0)]],
                     device const half* left [[buffer(1)]],
                     device const half* right [[buffer(2)]],
                     device float* result [[buffer(3)]],
                     threadgroup float* a [[threadgroup(0)]],
                     threadgroup float* b [[threadgroup(1)]],
                     threadgroup float* c [[threadgroup(2)]],
                     uint2 group [[threadgroup_position_in_grid]],
                     uint thread_index [[thread_index_in_threadgroup]]) {
    const uint rows = p[0], depth = p[1], columns = p[2];
    device const half* first = left + p[5];
    device const half* second = right + p[6];
    simdgroup_float8x8 sum(0.0f);
    for (uint start = 0; start < depth; start += 8) {
        for (uint cell = thread_index; cell < 64; cell += 32) {
            const uint high = cell / 8, low = cell % 8;
            const uint row = group.y * 8 + high, column = group.x * 8 + low;
            a[cell] = row < rows && start + low < depth ? float(first[row * depth + start + low]) : 0.0f;
            b[cell] = column < columns && start + high < depth ? float(second[(start + high) * columns + column]) : 0.0f;
        }
        threadgroup_barrier(mem_flags::mem_threadgroup);
        simdgroup_float8x8 one, two;
        simdgroup_load(one, a, 8);
        simdgroup_load(two, b, 8);
        simdgroup_multiply_accumulate(sum, one, two, sum);
        threadgroup_barrier(mem_flags::mem_threadgroup);
    }
    simdgroup_store(sum, c, 8);
    threadgroup_barrier(mem_flags::mem_threadgroup);
    for (uint cell = thread_index; cell < 64; cell += 32) {
        const uint row = group.y * 8 + cell / 8, column = group.x * 8 + cell % 8;
        if (row < rows && column < columns) {
            result[p[4] + row * p[3] + column] = c[cell];
        }
    }
}
//:tensor
#include <metal_stdlib>
#include <metal_tensor>
#include <MetalPerformancePrimitives/MetalPerformancePrimitives.h>
using namespace metal;
using namespace mpp::tensor_ops;

// One threadgroup computes a block of 64 rows and 32 columns with a tensor operation, which stops at the edges of the matrices.
kernel void multiply(constant uint* p [[buffer(0)]],
                     device half* left [[buffer(1)]],
                     device half* right [[buffer(2)]],
                     device float* result [[buffer(3)]],
                     uint2 group [[threadgroup_position_in_grid]]) {
    const int rows = p[0], depth = p[1], columns = p[2], stride = p[3];
    using sides = dextents<int32_t, 2>;
    tensor<device half, sides, tensor_inline> a(left + p[5], sides(depth, rows));
    tensor<device half, sides, tensor_inline> b(right + p[6], sides(columns, depth));
    tensor<device float, sides, tensor_inline> c(result + p[4], sides(columns, rows), array<int32_t, 2>{1, stride});
    constexpr auto descriptor = matmul2d_descriptor(64, 32, static_cast<int>(dynamic_extent), false, false, false);
    matmul2d<descriptor, execution_simdgroups<4>> product;
    auto own_a = a.slice(0, int(group.y) * 64);
    auto own_b = b.slice(int(group.x) * 32, 0);
    auto own_c = c.slice(int(group.x) * 32, int(group.y) * 64);
    product.run(own_a, own_b, own_c);
}
