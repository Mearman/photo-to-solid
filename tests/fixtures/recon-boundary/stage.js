// A made-up stage, which stands for upstream's in the self-test of scripts/check_recon_boundary.py.
export function orderByCoverage(views, limits) {
  const shares = new Map();
  for (const view of views) {
    const inside = view.places.filter(([x, y]) => x >= limits.border && y >= limits.border);
    shares.set(view.name, inside.length / Math.max(1, view.places.length));
  }
  return [...views].sort((one, two) => shares.get(two.name) - shares.get(one.name));
}

export function spanOf(depths, share = 0.05) {
  const known = depths.filter((depth) => Number.isFinite(depth) && depth > 0).sort((a, b) => a - b);
  if (known.length === 0) return null;
  const low = known[Math.floor(share * (known.length - 1))];
  const high = known[Math.ceil((1 - share) * (known.length - 1))];
  return { low: low * 0.8, high: high * 1.25, count: known.length };
}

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
