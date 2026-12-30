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

//:unpack-int8-32
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let columns = parameter(1u);
    let column = group.x * 64u + lane;
    if column >= columns { return; }
    let block = group.y * parameter(2u) + column / 32u * 10u;
    let code = extractBits(stored[block + 2u + column % 32u / 4u], column % 4u * 8u, 8u);
    let value = bitcast<f32>(stored[block]) * f32(i32(code) - bitcast<i32>(stored[block + 1u]));
    result[group.y * columns + column] = real(value);
}

//:unpack-int4-32
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let columns = parameter(1u);
    let column = group.x * 64u + lane;
    if column >= columns { return; }
    let block = group.y * parameter(2u) + column / 32u * 6u;
    let code = extractBits(stored[block + 2u + column % 32u / 8u], column % 8u * 4u, 4u);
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

//:gather-image
// Here the fifth and sixth parameter are the height and width of the kernel, and the second source is the window of `orchestrator::neural`.
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let count = parameter(1u);
    let index = group.x * 64u + lane;
    if index >= count { return; }
    let place = parameter(2u) + index;
    let wide = parameter(5u);
    let area = parameter(4u) * wide;
    let cell = group.y % area;
    let across = neighbours[2];
    // A place before the image wraps to a number that no side reaches.
    let line = place / across * neighbours[3] + cell / wide * neighbours[5] + neighbours[7];
    let column = place % across * neighbours[4] + cell % wide * neighbours[6] + neighbours[8];
    var value = 0.0;
    if line < neighbours[0] && column < neighbours[1] {
        value = activations[group.y / area * parameter(3u) + line * neighbours[1] + column];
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

//:numbers
// Steps on single numbers. The first source holds rows of the numbers, and the second what every row shares.
@group(0) @binding(1) var<storage, read> rows: array<f32>;
@group(0) @binding(2) var<storage, read> shared_by_all: array<f32>;
@group(0) @binding(3) var<storage, read_write> result: array<f32>;

//:places
// Each thread computes one number. Parameters: the numbers of the result, the length of a row, the groups along the first axis, the parts of a row or the code of a function, and two parameters of it.
fn place(group: vec3<u32>, lane: u32) -> u32 {
    return (group.y * parameter(2u) + group.x) * 64u + lane;
}

//:map
// Large angles lose no digits when whole turns are taken away in two parts. Each is one operation, which no compiler may reorder.
fn turned(number: f32) -> f32 {
    let turns = round(number / 6.2831855);
    return fma(turns, 1.7484555e-7, fma(turns, -6.2831855, number));
}

fn error_function(number: f32) -> f32 {
    let size = abs(number);
    let part = 1.0 / (1.0 + 0.3275911 * size);
    let sum = ((((1.0614054 * part - 1.453152) * part + 1.4214137) * part - 0.28449674) * part + 0.2548296) * part;
    let value = 1.0 - sum * exp(-size * size);
    return select(value, -value, number < 0.0);
}

fn function(number: f32) -> f32 {
    let low = bitcast<f32>(parameter(4u));
    let high = bitcast<f32>(parameter(5u));
    switch parameter(3u) {
        case 0u: { return max(number, 0.0); }
        case 1u: { return 1.0 / (1.0 + exp(-number)); }
        case 2u: { return error_function(number); }
        case 3u: { return exp(number); }
        case 4u: { return sqrt(number); }
        case 5u: { return sin(turned(number)); }
        case 6u: { return cos(turned(number)); }
        case 7u: { return floor(number); }
        case 8u: { return -number; }
        case 9u: { return select(0.0, 1.0, number == 0.0); }
        case 10u: { return number * low + high; }
        default: { return min(max(number, low), high); }
    }
}

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = place(group, lane);
    if index >= parameter(0u) { return; }
    result[index] = function(rows[index]);
}

//:combine
fn power(one: f32, two: f32) -> f32 {
    if two == 2.0 { return one * one; }
    return pow(one, two);
}

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = place(group, lane);
    if index >= parameter(0u) { return; }
    let length = parameter(1u);
    let parts = parameter(3u);
    let start = index / length * parts * length + index % length;
    let one = rows[start];
    let code = parameter(4u);
    var value = one;
    if code >= 11u {
        for (var part = 1u; part < parts; part++) {
            let other = rows[start + part * length];
            value = select(min(value, other), max(value, other), code == 11u);
        }
        result[index] = value;
        return;
    }
    let two = rows[start + length];
    switch code {
        case 0u: { value = one + two; }
        case 1u: { value = one - two; }
        case 2u: { value = one * two; }
        case 3u: { value = one / two; }
        case 4u: { value = power(one, two); }
        case 5u: { value = select(0.0, 1.0, one == two); }
        case 6u: { value = select(0.0, 1.0, one >= two); }
        case 7u: { value = select(0.0, 1.0, one > two); }
        case 8u: { value = select(0.0, 1.0, one < two); }
        case 9u: { value = one - two * floor(one / two); }
        default: { value = select(two, rows[start + 2u * length], one == 0.0); }
    }
    result[index] = value;
}

//:blend
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = place(group, lane);
    if index >= parameter(0u) { return; }
    let length = parameter(1u);
    let parts = parameter(3u);
    let column = index % length;
    let start = index / length * parts * length + column;
    var sum = 0.0;
    for (var part = 0u; part < parts; part++) {
        sum += rows[start + part * length] * shared_by_all[part * length + column];
    }
    result[index] = sum;
}

//:quantise
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let index = place(group, lane);
    if index >= parameter(0u) { return; }
    let least = shared_by_all[0];
    var step = (shared_by_all[1] - least) / 255.0;
    if step == 0.0 { step = 1.0; }
    let zero = round(clamp(-least / step, 0.0, 255.0));
    result[index] = clamp(round(rows[index] / step) + zero, 0.0, 255.0) - zero;
}

//:rows
// Each group computes one row. Parameters: the rows, their length, the groups along the first axis, and what is added to the variance.
var<workgroup> parts: array<f32, 64>;

fn total() -> f32 {
    var sum = 0.0;
    for (var other = 0u; other < 64u; other++) {
        sum += parts[other];
    }
    return sum;
}

//:shares
var<workgroup> largest: array<f32, 64>;

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let row = group.y * parameter(2u) + group.x;
    let length = parameter(1u);
    let start = row * length;
    let end = select(0u, length, row < parameter(0u));
    // The least number of FP32. One more digit rounded up is beyond it, which a browser refuses.
    var most = -3.4028234e38;
    for (var column = lane; column < end; column += 64u) {
        most = max(most, rows[start + column]);
    }
    largest[lane] = most;
    workgroupBarrier();
    for (var other = 0u; other < 64u; other++) {
        most = max(most, largest[other]);
    }
    var sum = 0.0;
    for (var column = lane; column < end; column += 64u) {
        sum += exp(rows[start + column] - most);
    }
    parts[lane] = sum;
    workgroupBarrier();
    let all = total();
    for (var column = lane; column < end; column += 64u) {
        result[start + column] = exp(rows[start + column] - most) / all;
    }
}

//:normalise
@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let row = group.y * parameter(2u) + group.x;
    let length = parameter(1u);
    let start = row * length;
    let end = select(0u, length, row < parameter(0u));
    var sum = 0.0;
    for (var column = lane; column < end; column += 64u) {
        sum += rows[start + column];
    }
    parts[lane] = sum;
    workgroupBarrier();
    let mean = total() / f32(length);
    workgroupBarrier();
    sum = 0.0;
    for (var column = lane; column < end; column += 64u) {
        let apart = rows[start + column] - mean;
        sum += apart * apart;
    }
    parts[lane] = sum;
    workgroupBarrier();
    let size = sqrt(total() / f32(length) + bitcast<f32>(parameter(3u)));
    for (var column = lane; column < end; column += 64u) {
        result[start + column] = (rows[start + column] - mean) / size;
    }
}

//:summary
var<workgroup> least: array<f32, 64>;
var<workgroup> most: array<f32, 64>;

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let row = group.y * parameter(2u) + group.x;
    let length = parameter(1u);
    let start = row * length;
    let inside = row < parameter(0u);
    let end = select(0u, length, inside);
    var ends = vec2<f32>(0.0);
    var sum = 0.0;
    for (var column = lane; column < end; column += 64u) {
        let number = rows[start + column];
        ends = vec2<f32>(min(ends.x, number), max(ends.y, number));
        sum += number;
    }
    least[lane] = ends.x;
    most[lane] = ends.y;
    parts[lane] = sum;
    workgroupBarrier();
    if lane != 0u || !inside { return; }
    for (var other = 1u; other < 64u; other++) {
        ends = vec2<f32>(min(ends.x, least[other]), max(ends.y, most[other]));
    }
    result[row * 3u] = ends.x;
    result[row * 3u + 1u] = ends.y;
    result[row * 3u + 2u] = total() / f32(length);
}

//:product
// Multiplies pairs of matrices. A row starts with the number of its pair, so rows are read as words: a small whole number read as FP32 may become 0. Parameters: the rows, the common side, and the columns of the result.
@group(0) @binding(1) var<storage, read> rows: array<u32>;
@group(0) @binding(2) var<storage, read> rights: array<f32>;
@group(0) @binding(3) var<storage, read_write> result: array<f32>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) at: vec3<u32>) {
    let shared_side = parameter(1u);
    let columns = parameter(2u);
    if at.x >= columns || at.y >= parameter(0u) { return; }
    let start = at.y * (shared_side + 1u);
    let right = rows[start] * shared_side * columns + at.x;
    var sum = 0.0;
    for (var index = 0u; index < shared_side; index++) {
        sum += bitcast<f32>(rows[start + 1u + index]) * rights[right + index * columns];
    }
    result[at.y * columns + at.x] = sum;
}

//:nearest
// Finds for each descriptor the two nearest of others. Parameters: rows, the descriptors to choose from, and the groups along the first axis. A descriptor is 32 words of four bytes.
@group(0) @binding(1) var<storage, read> queries: array<u32>;
@group(0) @binding(2) var<storage, read> others: array<u32>;
@group(0) @binding(3) var<storage, read_write> result: array<f32>;

const none = 0xffffffffu;
// The index of the nearest, and the squared distances to it and to the second nearest.
var<workgroup> found: array<vec3<u32>, 64>;

fn better(one: vec3<u32>, two: vec3<u32>) -> vec3<u32> {
    if two.y < one.y || (two.y == one.y && two.x < one.x) {
        return vec3<u32>(two.xy, min(two.z, one.y));
    }
    return vec3<u32>(one.xy, min(one.z, two.y));
}

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let row = group.y * parameter(2u) + group.x;
    // The compiler of Windows' software adapter crashes on a return before a barrier, so a group beyond the last row goes through the barrier with nothing to choose from.
    let exists = row < parameter(0u);
    let count = select(0u, parameter(1u), exists);
    var best = vec3<u32>(none);
    for (var index = lane; index < count; index += 64u) {
        var sum = 0u;
        for (var word = 0u; word < 32u; word++) {
            let one = queries[row * 32u + word];
            let two = others[index * 32u + word];
            let shifts = vec4<u32>(0u, 8u, 16u, 24u);
            let step = vec4<i32>((vec4<u32>(one) >> shifts) & vec4<u32>(255u))
                - vec4<i32>((vec4<u32>(two) >> shifts) & vec4<u32>(255u));
            let squares = vec4<u32>(step * step);
            sum += squares.x + squares.y + squares.z + squares.w;
        }
        best = better(best, vec3<u32>(index, sum, none));
    }
    found[lane] = best;
    workgroupBarrier();
    if lane == 0u && exists {
        for (var other = 1u; other < 64u; other++) {
            best = better(best, found[other]);
        }
        result[row * 3u] = f32(best.x);
        result[row * 3u + 1u] = f32(best.y);
        result[row * 3u + 2u] = select(f32(best.z), 16777216.0, best.z == none);
    }
}

//:plane-cost
// Scores planes at the pixels of one view by another view. The computation is `window_cost` of `crates/reconstruction/src/mvs.rs` in WebSfM 1.2.0, copyright (c) 2026 Felix Dahle, MIT licence. Parameters: rows, places in a row, the width and height of the first view, and the parity of its pixels. The layout of the pair is in `crates/orchestrator/src/stereo.rs`.
@group(0) @binding(1) var<storage, read> planes: array<f32>;
@group(0) @binding(2) var<storage, read> pair: array<u32>;
@group(0) @binding(3) var<storage, read_write> result: array<f32>;

const unseen = 3.0;
const flat_patch = 1e-6;

fn number(index: u32) -> f32 {
    return bitcast<f32>(pair[index]);
}

fn grey(first: u32, index: u32) -> f32 {
    return f32(extractBits(pair[first + index / 4u], index % 4u * 8u, 8u));
}

fn cost(pixel: vec2<i32>, depth: f32, normal: vec3<f32>) -> f32 {
    let size = vec2<i32>(i32(pair[0]), i32(pair[1]));
    let other = vec2<u32>(pair[2], pair[3]);
    let second = 32u + (pair[0] * pair[1] + 3u) / 4u;
    let focal = vec2<f32>(number(8u), number(9u));
    let centre = vec2<f32>(number(10u), number(11u));
    let offset = depth * dot(normal, vec3<f32>((vec2<f32>(pixel) - centre) / focal, 1.0));
    if depth <= 0.0 || abs(offset) < 1e-9 { return 2.0; }
    let turn_x = vec3<f32>(number(16u), number(17u), number(18u));
    let turn_y = vec3<f32>(number(19u), number(20u), number(21u));
    let turn_z = vec3<f32>(number(22u), number(23u), number(24u));
    let shift = vec3<f32>(number(25u), number(26u), number(27u));
    let middle = grey(32u, u32(pixel.y * size.x + pixel.x));
    let step = i32(pair[5]);
    let half = i32(pair[4]) / step * step;
    var count = 0;
    var start = 0.0;
    var total = 0.0;
    // The weighted sums of both greys, then those of their squares and of their product.
    var sums = vec2<f32>(0.0);
    var squares = vec3<f32>(0.0);
    for (var y = -half; y <= half; y += step) {
        for (var x = -half; x <= half; x += step) {
            let place = pixel + vec2<i32>(x, y);
            if any(place < vec2<i32>(0)) || any(place >= size) { continue; }
            let ray = vec3<f32>((vec2<f32>(place) - centre) / focal, 1.0);
            let towards = dot(normal, ray) / offset;
            let seen = vec3<f32>(dot(turn_x, ray), dot(turn_y, ray), dot(turn_z, ray)) + shift * towards;
            if seen.z * towards <= 0.0 { return unseen; }
            var at = vec2<f32>(number(12u), number(13u)) * (seen.xy / seen.z)
                + vec2<f32>(number(14u), number(15u));
            if !(at.x >= 0.0 && at.y >= 0.0 && at.x < f32(other.x) && at.y < f32(other.y)) { return unseen; }
            at = min(at, vec2<f32>(other - vec2<u32>(1u)));
            let low = vec2<u32>(at);
            let high = min(low + vec2<u32>(1u), other - vec2<u32>(1u));
            let part = at - vec2<f32>(low);
            let upper = mix(grey(second, low.y * other.x + low.x), grey(second, low.y * other.x + high.x), part.x);
            let lower = mix(grey(second, high.y * other.x + low.x), grey(second, high.y * other.x + high.x), part.x);
            let theirs = mix(upper, lower, part.y);
            if count == 0 { start = theirs; }
            // Both are taken as differences, so that the sums stay small and lose no digits.
            let greys = vec2<f32>(grey(32u, u32(place.y * size.x + place.x)) - middle, theirs - start);
            let weight = exp(-f32(x * x + y * y) * number(6u) - greys.x * greys.x * number(7u));
            total += weight;
            sums += weight * greys;
            squares += weight * greys.xyx * greys.xyy;
            count++;
        }
    }
    if count < 4 { return unseen; }
    let means = sums / total;
    let spread = squares / total - means.xyx * means.xyy;
    if spread.x < flat_patch { return unseen; }
    if spread.y < flat_patch { return 2.0; }
    return 1.0 - clamp(spread.z / sqrt(spread.x * spread.y), -1.0, 1.0);
}

@compute @workgroup_size(64)
fn main(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) lane: u32) {
    let places = parameter(1u);
    let place = group.x * 64u + lane;
    if place >= places { return; }
    let index = group.y * places + place;
    let across = (parameter(2u) + 1u) / 2u;
    let line = place / across;
    let column = 2u * (place % across) + ((line + parameter(4u)) & 1u);
    var value = unseen;
    if column < parameter(2u) {
        let plane = vec4<f32>(planes[index * 4u], planes[index * 4u + 1u], planes[index * 4u + 2u], planes[index * 4u + 3u]);
        value = cost(vec2<i32>(i32(column), i32(line)), plane.x, plane.yzw);
    }
    result[index] = value;
}
