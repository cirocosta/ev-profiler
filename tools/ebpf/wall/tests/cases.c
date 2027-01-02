// Programs that are hard to record. The first argument says which.
#define _GNU_SOURCE
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define NOINLINE __attribute__((noinline))

static char *self;
static pthread_t other;
static volatile int sink;

NOINLINE void spin(int ms)
{
	struct timespec t;
	long end;

	clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t);
	end = t.tv_sec * 1000 + t.tv_nsec / 1000000 + ms;
	do
		clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t);
	while (t.tv_sec * 1000 + t.tv_nsec / 1000000 < end);
}

// the program that a thread other than the first runs.
static void *replace(void *none)
{
	spin(20);
	execl(self, self, "sleep", NULL);
	return none;
}

NOINLINE int nested(int depth)
{
	if (depth == 0)
		spin(2);
	else
		sink = nested(depth - 1) + 1;
	return sink;
}

static void ignore(int signal)
{
	(void)signal;
}

// sleeps, and is woken once by a thread that it does not wait for.
static void *sleeper(void *none)
{
	int i;

	for (i = 0; i < 40; i++)
		usleep(5000);
	return none;
}

int main(int count, char **arguments)
{
	const char *which = count > 1 ? arguments[1] : "";

	self = arguments[0];
	if (!strcmp(which, "sleep")) {
		usleep(200000);
	} else if (!strcmp(which, "replace")) {
		pthread_create(&other, NULL, replace, NULL);
		pthread_join(other, NULL);
	} else if (!strcmp(which, "nested")) {
		nested(99);
		nested(0);
	} else if (!strcmp(which, "signal")) {
		signal(SIGUSR1, ignore);
		pthread_create(&other, NULL, sleeper, NULL);
		pthread_setname_np(other, "sleeper");
		spin(150);
		pthread_kill(other, SIGUSR1);
		pthread_join(other, NULL);
	} else if (!strcmp(which, "spin")) {
		spin(400);
	} else {
		return 3;
	}
	return 0;
}
