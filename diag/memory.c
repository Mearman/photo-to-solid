#include <mach/mach.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <sys/mman.h>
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
static uint64_t *take(uint64_t size, int map) {
  uint64_t *m = map ? mmap(0, size, PROT_READ | PROT_WRITE, MAP_ANON | MAP_PRIVATE, -1, 0) : malloc(size), x = 1;
  for (uint64_t i = 0; i < size / 8; i++) m[i] = x = x * 6364136223846793005ull + 1;
  return m;
}
static void attempt(int map, int wait, uint64_t size) {
  for (int i = 0; i < 6; i++) {
    if (wait) usleep(1100000);
    uint64_t before = figure(i ? 0 : "before");
    uint64_t *m = take(size, map);
    if (wait) usleep(1100000);
    uint64_t after = figure(i ? 0 : "after");
    volatile uint64_t keep = m[size / 16]; (void)keep;
    if (map) munmap(m, size); else free(m);
    printf("%s %s %4.0f MiB: figure %6.0f, fell %6.0f, share %.2f\n", map ? "mmap  " : "malloc", wait ? "waits " : "hurries", size / MIB, before / MIB, ((double)before - after) / MIB, ((double)before - after) / size);
    fflush(stdout);
  }
}
int main(int c, char **v) {
  if (c > 1) {
    uint64_t size = strtoull(v[1], 0, 10) << 20, *m = take(size, 1);
    puts("held"); fflush(stdout);
    for (;;) { for (uint64_t i = 0; i < size / 8; i += 512) m[i]++; usleep(20000); }
  }
  int map = atoi(getenv("MAP")), wait = atoi(getenv("WAIT"));
  attempt(map, wait, strtoull(getenv("SIZE"), 0, 10) << 20);
}
