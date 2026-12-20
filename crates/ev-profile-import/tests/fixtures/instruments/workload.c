// A workload for a `sample` fixture: a call tree that is known, with
// recursion and two threads, busy for about two seconds.
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>

#define NOINLINE __attribute__((noinline))

static volatile uint64_t sink;

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

NOINLINE static uint64_t mix(uint64_t x) {
    for (int i = 0; i < 4000; i++) {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    return x;
}

NOINLINE static uint64_t read_input(uint64_t seed) { return mix(seed) + 1; }

NOINLINE static uint64_t parse(uint64_t seed) {
    uint64_t total = 0;
    for (int i = 0; i < 3; i++) total += read_input(seed + (uint64_t)i);
    return total + mix(seed);
}

NOINLINE static uint64_t descend(uint64_t seed, int depth) {
    if (depth == 0) return mix(seed);
    return descend(seed + 1, depth - 1) + (uint64_t)depth;
}

NOINLINE static uint64_t draw(uint64_t seed) { return mix(mix(seed)) + 2; }

NOINLINE static uint64_t render(uint64_t seed) { return draw(seed) + descend(seed, 6); }

NOINLINE static void *worker(void *until) {
    while (now() < *(double *)until) sink += render(sink + 7);
    return NULL;
}

int main(void) {
    double until = now() + 2.5;
    pthread_t thread;
    pthread_create(&thread, NULL, worker, &until);
    while (now() < until) sink += parse(sink + 3);
    pthread_join(thread, NULL);
    printf("%llu\n", (unsigned long long)sink);
    return 0;
}
