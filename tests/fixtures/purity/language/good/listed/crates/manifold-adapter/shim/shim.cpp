#include "manifold.h"

// Copies at most size * 3 values.
extern "C" int mesh_union(const Mesh *left, const Mesh *right, double *out, size_t size) {
  Mesh result = manifold::Union(*left, *right);
  if (!result.valid()) {
    return -1;
  }
  std::memcpy(out, result.positions(), size);
  return result.status()->code;
}
