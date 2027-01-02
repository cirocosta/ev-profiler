// Runs, sleeps and waits for a lock, and prints how long it did each by its
// own clocks: nanoseconds of wall time, on a CPU, asleep and at the lock.
#define _GNU_SOURCE
#include <pthread.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

#define NOINLINE __attribute__((noinline))

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static long slept, locked;

static long now(int clock)
{
	struct timespec t;

	clock_gettime(clock, &t);
	return t.tv_sec * 1000000000L + t.tv_nsec;
}

NOINLINE void spin(long ns)
{
	long end = now(CLOCK_THREAD_CPUTIME_ID) + ns;

	while (now(CLOCK_THREAD_CPUTIME_ID) < end)
		;
}

NOINLINE void nap(void)
{
	long from = now(CLOCK_MONOTONIC);

	usleep(4000);
	slept += now(CLOCK_MONOTONIC) - from;
}

NOINLINE void take(void)
{
	long from = now(CLOCK_MONOTONIC);

	pthread_mutex_lock(&lock);
	locked += now(CLOCK_MONOTONIC) - from;
	pthread_mutex_unlock(&lock);
}

NOINLINE void request(void)
{
	spin(2000000);
	nap();
	take();
}

// has the lock nearly always, and sleeps while it does.
NOINLINE void *hold(void *unused)
{
	pthread_setname_np(pthread_self(), "holder");
	for (;;) {
		pthread_mutex_lock(&lock);
		usleep(3000);
		pthread_mutex_unlock(&lock);
		usleep(300);
	}
	return unused;
}

int main(void)
{
	pthread_t holder;
	long from = now(CLOCK_MONOTONIC);
	// the thread has run before its program did, which is not recorded.
	long cpu = now(CLOCK_THREAD_CPUTIME_ID);

	pthread_create(&holder, 0, hold, 0);
	for (int i = 0; i < 100; i++)
		request();
	printf("%ld %ld %ld %ld\n", now(CLOCK_MONOTONIC) - from,
	       now(CLOCK_THREAD_CPUTIME_ID) - cpu, slept, locked);
	return 0;
}
