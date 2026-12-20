// a workload that draws "frames" and says when: as signposts, and as a
// log on its own clock. for learning how to line the two up.
#include <os/log.h>
#include <os/signpost.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

static uint64_t now(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW); }

__attribute__((noinline)) static uint64_t spin(uint64_t ns, uint64_t seed) {
    uint64_t end = now() + ns, x = seed;
    while (now() < end)
        for (int i = 0; i < 2000; i++) x = x * 6364136223846793005ull + 1442695040888963407ull;
    return x;
}
__attribute__((noinline)) static uint64_t build(uint64_t ns) { return spin(ns, 1) + 1; }
__attribute__((noinline)) static uint64_t paint_fast(uint64_t ns) { return spin(ns, 2) + 2; }
__attribute__((noinline)) static uint64_t paint_slow(uint64_t ns) { return spin(ns, 3) + 3; }

int main(void) {
    os_log_t log = os_log_create("dev.ev.frames", OS_LOG_CATEGORY_POINTS_OF_INTEREST);
    uint64_t tid;
    pthread_threadid_np(NULL, &tid);
    uint64_t real = clock_gettime_nsec_np(CLOCK_REALTIME), up = now();
    os_signpost_event_emit(log, OS_SIGNPOST_ID_EXCLUSIVE, "clock", "uptime_ns=%llu realtime_ns=%llu", up, real);
    FILE *out = fopen("frames.log", "w");
    fprintf(out, "pid %d tid %llu uptime_ns %llu realtime_ns %llu\n", getpid(), tid, up, real);
    uint64_t sink = 0;
    for (int serial = 1; serial <= 120; serial++) {
        uint64_t t0 = now();
        os_signpost_id_t id = os_signpost_id_make_with_pointer(log, (void *)(uintptr_t)serial);
        os_signpost_interval_begin(log, id, "frame", "serial=%d", serial);
        os_signpost_interval_begin(log, id, "build");
        sink += build(1000000);
        os_signpost_interval_end(log, id, "build");
        uint64_t t1 = now();
        os_signpost_interval_begin(log, id, "paint");
        sink += serial % 10 == 0 ? paint_slow(9000000) : paint_fast(1500000);
        os_signpost_interval_end(log, id, "paint");
        uint64_t t2 = now();
        os_signpost_interval_end(log, id, "frame");
        fprintf(out, "frame %d build %llu %llu paint %llu %llu\n", serial, t0, t1, t1, t2);
        usleep(8000);
    }
    fclose(out);
    return (int)(sink & 1);
}
