// a known number of everything that the one-liners of tools/ebpf count.
// `workload` does the work and then waits for a signal, so that bpftrace
// can still resolve its symbols. `workload exit` leaves.
#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#define NOINLINE __attribute__((noinline))

static void *volatile kept;

// 1000 x 100 bytes.
NOINLINE void small(void) {
    for (int i = 0; i < 1000; i++) { kept = malloc(100); free(kept); }
}

// 100 x 10000 bytes.
NOINLINE void large(void) {
    for (int i = 0; i < 100; i++) { kept = malloc(10000); free(kept); }
}

NOINLINE void allocate(void) { small(); large(); }

// one fault for each of 256 pages.
NOINLINE void touch(void) {
    size_t page = (size_t)sysconf(_SC_PAGESIZE), bytes = 256 * page;
    char *memory = mmap(0, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    madvise(memory, bytes, MADV_NOHUGEPAGE);
    for (size_t at = 0; at < bytes; at += page) ((volatile char *)memory)[at] = 1;
}

// 500 writes of one byte.
NOINLINE void emit(void) {
    int null = open("/dev/null", O_WRONLY);
    for (int i = 0; i < 500; i++) if (write(null, "x", 1) != 1) abort();
    close(null);
}

// 300 calls that only enter the kernel and come back.
NOINLINE void ask(void) {
    for (int i = 0; i < 300; i++) getppid();
}

// 200 sleeps of 1 ms. says how long they took by its own clock.
NOINLINE void nap(void) {
    struct timespec from, to, ms = {0, 1000000};
    clock_gettime(CLOCK_MONOTONIC, &from);
    for (int i = 0; i < 200; i++) nanosleep(&ms, 0);
    clock_gettime(CLOCK_MONOTONIC, &to);
    fprintf(stderr, "nap took %lld ns\n",
            (to.tv_sec - from.tv_sec) * 1000000000LL + to.tv_nsec - from.tv_nsec);
}

// 64 x 4096 bytes past the page cache.
NOINLINE void store(void) {
    void *block;
    if (posix_memalign(&block, 4096, 4096)) abort();
    memset(block, 1, 4096);
    int file = open("workload.out", O_CREAT | O_TRUNC | O_WRONLY | O_DIRECT, 0600);
    for (int i = 0; i < 64; i++) if (write(file, block, 4096) != 4096) abort();
    close(file);
    unlink("workload.out");
}

int main(int count, char **args) {
    (void)args;
    allocate();
    touch();
    emit();
    ask();
    nap();
    store();
    if (count < 2) pause();
    return 0;
}
