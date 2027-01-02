// Programs that are hard to record. The first argument says which.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define NOINLINE __attribute__((noinline))

#define MESSAGE (256 * 1024)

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

static int answers[2];
static volatile int client;

// answers what the first thread gives it.
static void *worker(void *none)
{
	char byte;

	while (read(answers[0], &byte, 1) == 1) {
		usleep(5000);
		if (write(client, &byte, 1) != 1)
			break;
	}
	return none;
}

// prints its port, and answers one connection, 5 ms for each byte. with a
// pool, it takes 20 ms and then another thread 5 ms more.
static int serve(int pool)
{
	struct sockaddr_in at = { .sin_family = AF_INET };
	socklen_t size = sizeof(at);
	int s = socket(AF_INET, SOCK_STREAM, 0), c;
	char byte;

	at.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	if (bind(s, (void *)&at, size) || listen(s, 1) ||
	    getsockname(s, (void *)&at, &size))
		return 1;
	printf("%d\n", ntohs(at.sin_port));
	fflush(stdout);
	if (pool) {
		if (pipe(answers))
			return 1;
		pthread_create(&other, NULL, worker, NULL);
		pthread_setname_np(other, "worker");
	}
	c = client = accept(s, NULL, NULL);
	while (pool && read(c, &byte, 1) == 1) {
		usleep(20000);
		if (write(answers[1], &byte, 1) != 1)
			return 1;
	}
	while (read(c, &byte, 1) == 1) {
		usleep(5000);
		if (write(c, &byte, 1) != 1)
			return 1;
	}
	return 0;
}

#define WRITTEN (16 * 1024 * 1024)

// writes to a file for as long as `ms`. those that write to the same file
// wait for a lock in the kernel, and for nothing that the others do.
static int share(const char *path, int ms)
{
	char *block = calloc(1, WRITTEN);
	int file = open(path, O_RDWR | O_CREAT, 0600);
	struct timespec t;
	long end;

	clock_gettime(CLOCK_MONOTONIC, &t);
	end = t.tv_sec * 1000 + t.tv_nsec / 1000000 + ms;
	do {
		if (pwrite(file, block, WRITTEN, 0) != WRITTEN)
			return 1;
		clock_gettime(CLOCK_MONOTONIC, &t);
	} while (t.tv_sec * 1000 + t.tv_nsec / 1000000 < end);
	return 0;
}

NOINLINE int ask(int port, int times)
{
	struct sockaddr_in at = { .sin_family = AF_INET, .sin_port = htons(port) };
	int s = socket(AF_INET, SOCK_STREAM, 0), i;
	char byte = 0;

	at.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	if (connect(s, (void *)&at, sizeof(at)))
		return 1;
	for (i = 0; i < times; i++)
		if (write(s, &byte, 1) != 1 || read(s, &byte, 1) != 1)
			return 1;
	return 0;
}

// passes messages to and fro over the loopback device for as long as it
// can. they are large, as the kernel then works more for each switch.
static void *chat(void *socket)
{
	int s = *(int *)socket;
	char *message = calloc(1, MESSAGE);

	while (send(s, message, MESSAGE, 0) == MESSAGE &&
	       recv(s, message, MESSAGE, MSG_WAITALL) == MESSAGE)
		;
	return NULL;
}

// waits for what nobody sends, so that only a timer ends each wait.
static void *listener(void *none)
{
	struct sockaddr_in at = { .sin_family = AF_INET };
	struct timeval limit = { .tv_usec = 3000 };
	int s = socket(AF_INET, SOCK_DGRAM, 0), i;
	char byte;

	at.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	if (bind(s, (void *)&at, sizeof(at)) ||
	    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &limit, sizeof(limit)))
		exit(1);
	for (i = 0; i < 300; i++)
		if (read(s, &byte, 1) != -1)
			exit(1);
	return none;
}

static int timeouts(void)
{
	struct sockaddr_in at = { .sin_family = AF_INET };
	socklen_t size = sizeof(at);
	int s = socket(AF_INET, SOCK_STREAM, 0), ends[4], i;
	pthread_t chatter;

	at.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	if (bind(s, (void *)&at, size) || listen(s, 16) ||
	    getsockname(s, (void *)&at, &size))
		return 1;
	for (i = 0; i < 4; i += 2) {
		ends[i] = socket(AF_INET, SOCK_STREAM, 0);
		if (connect(ends[i], (void *)&at, size))
			return 1;
		ends[i + 1] = accept(s, NULL, NULL);
	}
	for (i = 0; i < 4; i++) {
		pthread_create(&chatter, NULL, chat, &ends[i]);
		pthread_setname_np(chatter, "chatter");
	}
	pthread_create(&other, NULL, listener, NULL);
	pthread_setname_np(other, "listener");
	pthread_join(other, NULL);
	return 0;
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
	} else if (!strcmp(which, "serve")) {
		pthread_setname_np(pthread_self(), "server");
		return serve(0);
	} else if (!strcmp(which, "pool")) {
		pthread_setname_np(pthread_self(), "acceptor");
		return serve(1);
	} else if (!strcmp(which, "ask")) {
		return ask(atoi(arguments[2]), count > 3 ? atoi(arguments[3]) : 20);
	} else if (!strcmp(which, "share")) {
		return share(arguments[2], atoi(arguments[3]));
	} else if (!strcmp(which, "timeouts")) {
		return timeouts();
	} else if (!strcmp(which, "spin")) {
		spin(400);
	} else {
		return 3;
	}
	return 0;
}
