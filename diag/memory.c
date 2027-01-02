#include <mach/mach.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#define MIB (1024.0 * 1024.0)
static uint64_t figure(const char *when) {
  vm_statistics64_data_t v;
  mach_msg_type_number_t n = HOST_VM_INFO64_COUNT;
  host_statistics64(mach_host_self(), HOST_VM_INFO64, (host_info64_t)&v, &n);
  double p = getpagesize() / MIB;
  if (when)
    printf("  %-7s free %6.0f inactive %6.0f purgeable %5.0f | speculative %5.0f active %6.0f wired %5.0f compressor %5.0f swapouts %llu\n", when,
           v.free_count * p, v.inactive_count * p, v.purgeable_count * p, v.speculative_count * p, v.active_count * p, v.wire_count * p,
           v.compressor_page_count * p, (unsigned long long)v.swapouts);
  return ((uint64_t)v.free_count + v.inactive_count + v.purgeable_count) * getpagesize();
}
static uint64_t *take(uint64_t size) {
  uint64_t *m = malloc(size), x = 1;
  for (uint64_t i = 0; i < size / 8; i++) m[i] = x = x * 6364136223846793005ull + 1;
  return m;
}
static void attempt(const char *name, uint64_t size) {
  for (int i = 0; i < 6; i++) {
    uint64_t before = figure(i ? 0 : "before");
    uint64_t want = size ? size : before / 4;
    uint64_t *m = take(want);
    uint64_t after = figure(i ? 0 : "after");
    if (m[want / 16] == 0) puts("");
    free(m);
    printf("%s: figure %6.0f MiB, took %5.0f, fell %6.0f, share %.2f\n", name, before / MIB, want / MIB, ((double)before - after) / MIB,
           ((double)before - after) / want);
    fflush(stdout);
  }
}
int main(int c, char **v) {
  if (c > 1) {
    uint64_t size = strtoull(v[1], 0, 10) << 20, *m = take(size);
    puts("held"); fflush(stdout);
    for (;;) { for (uint64_t i = 0; i < size / 8; i += 512) m[i]++; usleep(20000); }
  }
  attempt("2 GiB  ", 2ull << 30);
  attempt("quarter", 0);
}
