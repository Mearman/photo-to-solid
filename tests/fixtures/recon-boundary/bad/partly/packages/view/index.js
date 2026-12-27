export const title = 'viewer';
export const show = (scene) => scene.draw(title);

export function joinTracks(pairs, size) {
  const parent = Array.from({ length: size }, (_, index) => index);
  const root = (index) => (parent[index] === index ? index : (parent[index] = root(parent[index])));
  for (const [one, two] of pairs) parent[root(one)] = root(two);
  const groups = new Map();
  for (let index = 0; index < size; index += 1) {
    const own = root(index);
    if (!groups.has(own)) groups.set(own, []);
    groups.get(own).push(index);
  }
  return [...groups.values()].filter((group) => group.length > 1);
}

export function average(points, weights) {
  const total = weights.reduce((sum, weight) => sum + weight, 0);
  const sums = [0, 0, 0];
  points.forEach((point, index) => {
    for (let axis = 0; axis < 3; axis += 1) sums[axis] += (point[axis] * weights[index]) / total;
  });
  return { x: sums[0], y: sums[1], z: sums[2], weight: total / points.length };
}
