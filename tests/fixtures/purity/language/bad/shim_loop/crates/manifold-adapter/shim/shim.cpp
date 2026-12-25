double total(const Mesh *mesh) {
  double sum = 0;
  for (size_t i = 0; i < mesh->size(); i = mesh->next(i)) {
    sum = mesh->add(sum, i);
  }
  return sum;
}
