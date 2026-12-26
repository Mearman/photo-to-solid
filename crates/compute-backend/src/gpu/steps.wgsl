// The steps of every kernel. `real` is f16 or f32 and is declared before this text.
//
// A matrix is stored row by row. `p` holds the parameters that each step names.
struct Parameters { p: array<vec4<u32>, 2> }

@group(0) @binding(0) var<uniform> u: Parameters;

fn parameter(index: u32) -> u32 {
    return u.p[index / 4u][index % 4u];
}

//:unpack
// Unpacks weight rows. Parameters: rows, columns, words in a stored row.
@group(0) @binding(1) var<storage, read> stored: array<u32>;
@group(0) @binding(3) var<storage, read_write> result: array<real>;

//:unpack-fp16
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let columns = parameter(1u);
    let column = group.x * 64u + lane;
    if column >= columns { return; }
    let word = stored[group.y * parameter(2u) + column / 2u];
    result[group.y * columns + column] = real(unpack2x16float(word)[column % 2u]);
}

//:unpack-int8
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let columns = parameter(1u);
    let column = group.x * 64u + lane;
    if column >= columns { return; }
    let block = group.y * parameter(2u) + group.x * 18u;
    let code = extractBits(stored[block + 2u + lane / 4u], lane % 4u * 8u, 8u);
    let value = bitcast<f32>(stored[block]) * f32(i32(code) - bitcast<i32>(stored[block + 1u]));
    result[group.y * columns + column] = real(value);
}

//:unpack-int4
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let columns = parameter(1u);
    let column = group.x * 64u + lane;
    if column >= columns { return; }
    let block = group.y * parameter(2u) + group.x * 10u;
    let code = extractBits(stored[block + 2u + lane / 8u], lane % 8u * 4u, 4u);
    let value = bitcast<f32>(stored[block]) * f32(i32(code) - bitcast<i32>(stored[block + 1u]));
    result[group.y * columns + column] = real(value);
}

//:gather
// Gathers for a range of positions the inputs that each weight column meets. Parameters: rows of the result, positions of the range, its first position, all positions, and the depth, height, and width of a dense grid.
@group(0) @binding(1) var<storage, read> activations: array<f32>;
@group(0) @binding(2) var<storage, read> neighbours: array<u32>;
@group(0) @binding(3) var<storage, read_write> result: array<real>;

//:gather-plain
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let count = parameter(1u);
    let index = group.x * 64u + lane;
    if index >= count { return; }
    let value = activations[group.y * parameter(3u) + parameter(2u) + index];
    result[group.y * count + index] = real(value);
}

//:gather-dense
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let count = parameter(1u);
    let index = group.x * 64u + lane;
    if index >= count { return; }
    let position = parameter(2u) + index;
    let size = vec3<u32>(parameter(4u), parameter(5u), parameter(6u));
    let neighbour = group.y % 27u;
    // Each coordinate is one higher than the neighbour's, so that none is negative.
    let place = vec3<u32>(position / (size.y * size.z), position / size.z % size.y, position % size.z)
        + vec3<u32>(neighbour / 9u, neighbour / 3u % 3u, neighbour % 3u);
    var value = 0.0;
    if all(place > vec3<u32>(0u)) && all(place <= size) {
        let cell = place - vec3<u32>(1u);
        value = activations[group.y / 27u * parameter(3u) + (cell.x * size.y + cell.y) * size.z + cell.z];
    }
    result[group.y * count + index] = real(value);
}

//:gather-sparse
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let count = parameter(1u);
    let index = group.x * 64u + lane;
    if index >= count { return; }
    let positions = parameter(3u);
    let source = neighbours[group.y % 27u * positions + parameter(2u) + index];
    var value = 0.0;
    if source < positions {
        value = activations[group.y / 27u * positions + source];
    }
    result[group.y * count + index] = real(value);
}

//:multiply
// Multiplies two matrices. Parameters: rows of the left one, their common side, columns of the right one, the columns of the whole result, the first word of the result in it, and the first number of each source.
@group(0) @binding(1) var<storage, read> left: array<real>;
@group(0) @binding(2) var<storage, read> right: array<real>;
@group(0) @binding(3) var<storage, read_write> result: array<f32>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) place: vec3<u32>) {
    let depth = parameter(1u);
    let columns = parameter(2u);
    if place.x >= columns || place.y >= parameter(0u) { return; }
    let row = parameter(5u) + place.y * depth;
    let column = parameter(6u) + place.x;
    var sum = 0.0;
    for (var index = 0u; index < depth; index++) {
        sum += f32(left[row + index]) * f32(right[column + index * columns]);
    }
    result[parameter(4u) + place.y * parameter(3u) + place.x] = sum;
}

//:halve
// Copies rows of numbers, scaled and turned if asked. Parameters: rows, columns, the first number of the source, the columns of the whole source, the scale (FP32), and whether rows become columns.
@group(0) @binding(1) var<storage, read> source: array<f32>;
@group(0) @binding(3) var<storage, read_write> result: array<real>;

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let columns = parameter(1u);
    let column = group.x * 64u + lane;
    if column >= columns { return; }
    let value = source[parameter(2u) + group.y * parameter(3u) + column] * bitcast<f32>(parameter(4u));
    let turned = parameter(5u) != 0u;
    result[select(group.y * columns + column, column * parameter(0u) + group.y, turned)] = real(value);
}

//:softmax
// Turns each row of scores into weights that add up to 1, and writes the row as a column. Parameters: rows, columns.
@group(0) @binding(1) var<storage, read> scores: array<f32>;
@group(0) @binding(3) var<storage, read_write> result: array<real>;

var<workgroup> largest: array<f32, 64>;
var<workgroup> total: array<f32, 64>;

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let rows = parameter(0u);
    let columns = parameter(1u);
    let start = group.x * columns;
    var most = scores[start];
    for (var column = lane; column < columns; column += 64u) {
        most = max(most, scores[start + column]);
    }
    largest[lane] = most;
    workgroupBarrier();
    for (var other = 0u; other < 64u; other++) {
        most = max(most, largest[other]);
    }
    var sum = 0.0;
    for (var column = lane; column < columns; column += 64u) {
        sum += exp(scores[start + column] - most);
    }
    total[lane] = sum;
    workgroupBarrier();
    sum = 0.0;
    for (var other = 0u; other < 64u; other++) {
        sum += total[other];
    }
    for (var column = lane; column < columns; column += 64u) {
        result[column * rows + group.x] = real(exp(scores[start + column] - most) / sum);
    }
}

//:number
// Writes the number of the submission as its last step. Parameters: the number, its place.
@group(0) @binding(3) var<storage, read_write> result: array<u32>;

@compute @workgroup_size(1)
fn main() {
    result[parameter(1u)] = parameter(0u);
}

//:multiply-cooperative
// The product of `multiply` on the GPU's matrix units. One subgroup computes a block of `side` rows and columns, and what lies beyond a matrix is 0. The words in capitals are filled in for the device.
@group(0) @binding(1) var<storage, read> left: array<real>;
@group(0) @binding(2) var<storage, read> right: array<real>;
@group(0) @binding(3) var<storage, read_write> result: array<f32>;

const side = SIDEu;
const cells = side * side;
const lanes = LANESu;

var<workgroup> one: array<f16, cells>;
var<workgroup> two: array<f16, cells>;
var<workgroup> product: array<f16, cells>;
// Nothing writes to it, so it holds the zeros of its start.
var<workgroup> nothing: array<f16, cells>;
var<workgroup> sums: array<f32, cells>;

@compute @workgroup_size(LANES)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let rows = parameter(0u);
    let depth = parameter(1u);
    let columns = parameter(2u);
    for (var start = 0u; start < depth; start += side) {
        for (var cell = lane; cell < cells; cell += lanes) {
            let high = cell / side;
            let low = cell % side;
            let row = group.y * side + high;
            let column = group.x * side + low;
            var value = 0.0h;
            if row < rows && start + low < depth {
                value = left[parameter(5u) + row * depth + start + low];
            }
            one[cell] = value;
            value = 0.0h;
            if column < columns && start + high < depth {
                value = right[parameter(6u) + (start + high) * columns + column];
            }
            two[cell] = value;
        }
        workgroupBarrier();
        let block = coopMultiplyAdd(
            coopLoadT<coop_matSIDExSIDE<f16, A>>(&one[0], side),
            coopLoadT<coop_matSIDExSIDE<f16, B>>(&two[0], side),
            coopLoadT<coop_matSIDExSIDE<f16, C>>(&nothing[0], side),
        );
        coopStoreT(block, &product[0], side);
        workgroupBarrier();
        for (var cell = lane; cell < cells; cell += lanes) {
            sums[cell] += f32(product[cell]);
        }
        workgroupBarrier();
    }
    for (var cell = lane; cell < cells; cell += lanes) {
        let row = group.y * side + cell / side;
        let column = group.x * side + cell % side;
        if row < rows && column < columns {
            result[parameter(4u) + row * parameter(3u) + column] = sums[cell];
        }
    }
}
