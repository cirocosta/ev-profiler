// says when the threads of the recorded processes leave and enter a CPU,
// with the stack they leave it from, and samples them in between.
#include <linux/bpf.h>
#include <linux/bpf_perf_event.h>
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>
#include <bpf/bpf_core_read.h>

// the members that are read. the loader finds where the running kernel
// has them.
struct thread_info {
	struct {
		__u32 count;
	} preempt; // arm64. x86 counts for each CPU, not for each thread.
} __attribute__((preserve_access_index));

struct task_struct {
	struct thread_info thread_info;
	int pid;
	int tgid;
	char comm[16];
} __attribute__((preserve_access_index));

#define DEPTH 127
#define STACK_BYTES (DEPTH * sizeof(__u64))
#define TASK_DEAD 0x80

enum kind {
	OUT = 1,    // left the CPU. `since` is when it had entered it, or 0.
	IN = 2,     // entered a CPU. `since` is when it became runnable, or 0,
	            // and `waker` the thread that made it so, or 0.
	SAMPLE = 3, // was on a CPU.
	EXEC = 4,   // the process runs another program from here on.
	BEGIN = 5,  // entered the function of span number `state`.
	END = 6,    // returned from it.
};

enum state {
	RUNNABLE = 0,
	BLOCKED = 1,
	DEAD = 2,
};

struct event {
	__u32 kind;
	__u32 tgid;
	__u32 tid;
	// counts the OUT and IN of a thread, so that a lost one is noticed.
	__u32 seq;
	__u64 time;
	__u64 since;
	__u32 state;
	__u32 kernel_bytes;
	__u32 user_bytes;
	__u32 waker;
	char comm[16];
	__u64 stack[2 * DEPTH];
};
#define HEAD_BYTES __builtin_offsetof(struct event, stack)

enum role {
	// the recorder. its children are recorded once they run a program.
	PARENT = 1,
	FORKED = 2,
	RECORDED = 3,
};

struct process {
	__u32 role;
	__u32 unused;
	// when it began to run its program, or 0 if that was not seen.
	__u64 began;
};

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 8192);
	__type(key, __u32);
	__type(value, struct process);
} processes SEC(".maps");

struct thread {
	__u64 entered;
	__u64 woken;
	__u32 seq;
	__u32 blocked;
	__u32 waker;
};

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 65536);
	__uint(map_flags, BPF_F_NO_PREALLOC);
	__type(key, __u32);
	__type(value, struct thread);
} threads SEC(".maps");

#define EVENT_BYTES (32 * 1024 * 1024)

struct {
	__uint(type, BPF_MAP_TYPE_RINGBUF);
	__uint(max_entries, EVENT_BYTES);
} events SEC(".maps");

// tells the recorder to read now. without it the recorder reads at its own
// pace: if every event woke it, it would take the CPU from the program,
// which is another event.
struct {
	__uint(type, BPF_MAP_TYPE_RINGBUF);
	__uint(max_entries, 64 * 1024);
} bells SEC(".maps");

#define MILLISECOND 1000000ULL

// an event is put together here. a sample can interrupt a switch where
// the clock is a hardware counter, so each has its own.
struct {
	__uint(type, BPF_MAP_TYPE_PERCPU_ARRAY);
	__uint(max_entries, 2);
	__type(key, __u32);
	__type(value, struct event);
} scratch SEC(".maps");

// events that found the ring buffer full.
struct {
	// the recorder reads this one, by its place.
	__u64 lost;
	__u64 last_bell;
} state = {};

static __always_inline int recorded(__u32 tgid)
{
	struct process *process = bpf_map_lookup_elem(&processes, &tgid);
	return process && process->role == RECORDED;
}

static __always_inline void ring_bell(struct event *event)
{
	struct process *process;
	__u64 now = event->time;

	if (now < state.last_bell + MILLISECOND)
		return;
	// the address space of a process is read while it lives, and a short
	// life can be over before the recorder looks by itself.
	process = bpf_map_lookup_elem(&processes, &event->tgid);
	if ((process && now < process->began + 20 * MILLISECOND) ||
	    bpf_ringbuf_query(&events, BPF_RB_AVAIL_DATA) > EVENT_BYTES / 4) {
		state.last_bell = now;
		bpf_ringbuf_output(&bells, &now, sizeof(now), 0);
	}
}

static __always_inline void send(struct event *event, __u64 bytes)
{
	if (bpf_ringbuf_output(&events, event, bytes, BPF_RB_NO_WAKEUP))
		__sync_fetch_and_add(&state.lost, 1);
	ring_bell(event);
}

static __always_inline void send_with_stacks(void *ctx, struct event *event)
{
	long kernel, user;

	kernel = bpf_get_stack(ctx, event->stack, STACK_BYTES, 0);
	if (kernel < 0 || kernel > STACK_BYTES)
		kernel = 0;
	user = bpf_get_stack(ctx, (char *)event->stack + kernel, STACK_BYTES,
			     BPF_F_USER_STACK);
	if (user < 0 || user > STACK_BYTES)
		user = 0;
	event->kernel_bytes = kernel;
	event->user_bytes = user;
	send(event, HEAD_BYTES + kernel + user);
}

static __always_inline void describe(struct event *event, __u32 kind,
				     struct task_struct *task, __u64 time)
{
	event->kind = kind;
	event->tgid = task->tgid;
	event->tid = task->pid;
	event->seq = 0;
	event->time = time;
	event->since = 0;
	event->state = 0;
	event->kernel_bytes = 0;
	event->user_bytes = 0;
	event->waker = 0;
	bpf_probe_read_kernel(event->comm, sizeof(event->comm), task->comm);
}

static __always_inline struct thread *thread(__u32 tid)
{
	struct thread *known = bpf_map_lookup_elem(&threads, &tid);
	struct thread fresh = {};

	if (known)
		return known;
	bpf_map_update_elem(&threads, &tid, &fresh, BPF_NOEXIST);
	return bpf_map_lookup_elem(&threads, &tid);
}

SEC("tp_btf/sched_switch")
int BPF_PROG(on_switch, _Bool preempt, struct task_struct *prev,
	     struct task_struct *next, unsigned int prev_state)
{
	__u64 now = bpf_ktime_get_ns();
	__u32 zero = 0, tid;
	struct event *event = bpf_map_lookup_elem(&scratch, &zero);
	struct thread *it;

	if (!event)
		return 0;
	if (recorded(prev->tgid) && (it = thread(prev->pid))) {
		int runnable = preempt || !prev_state;

		describe(event, OUT, prev, now);
		event->seq = ++it->seq;
		event->since = it->entered;
		event->state = runnable ? RUNNABLE : BLOCKED;
		it->entered = 0;
		it->woken = runnable ? now : 0;
		it->blocked = !runnable;
		if (!runnable && (prev_state & TASK_DEAD)) {
			event->state = DEAD;
			send(event, HEAD_BYTES);
			tid = prev->pid;
			bpf_map_delete_elem(&threads, &tid);
		} else {
			send_with_stacks(ctx, event);
		}
	}
	if (recorded(next->tgid) && (it = thread(next->pid))) {
		describe(event, IN, next, now);
		event->seq = ++it->seq;
		event->since = it->woken;
		event->waker = it->waker;
		it->entered = now;
		it->woken = 0;
		it->blocked = 0;
		it->waker = 0;
		send(event, HEAD_BYTES);
	}
	return 0;
}

#ifdef __TARGET_ARCH_x86
extern const int __preempt_count __ksym __weak;
#endif

// whether this is an interrupt, which has nothing to do with the thread
// that it interrupted.
static __always_inline int interrupted(struct task_struct *current)
{
	__u32 count;

#ifdef __TARGET_ARCH_x86
	// without the symbol it is not known, and no thread is blamed.
	if (!&__preempt_count)
		return 1;
	count = *(int *)bpf_this_cpu_ptr(&__preempt_count);
#else
	count = BPF_CORE_READ(current, thread_info.preempt.count);
#endif
	// a softirq that is served, hardirqs and NMIs. 0x200 is added where
	// softirqs are only held off.
	return count & 0x00ff0100;
}

static __always_inline void wake(struct thread *it)
{
	if (it->blocked && !it->woken)
		it->woken = bpf_ktime_get_ns();
}

// runs in the thread that wakes the other. sched_wakeup can run on the
// CPU that the other will be on.
SEC("tp_btf/sched_waking")
int BPF_PROG(on_waking, struct task_struct *task)
{
	struct task_struct *current = (void *)bpf_get_current_task_btf();
	__u32 tid = task->pid;
	struct thread *it = bpf_map_lookup_elem(&threads, &tid);

	if (!it)
		return 0;
	it->waker = interrupted(current) ? 0 : current->pid;
	wake(it);
	return 0;
}

// the thread can still be about to leave its CPU when sched_waking runs.
SEC("tp_btf/sched_wakeup")
int BPF_PROG(on_wakeup, struct task_struct *task)
{
	__u32 tid = task->pid;
	struct thread *it = bpf_map_lookup_elem(&threads, &tid);

	if (it)
		wake(it);
	return 0;
}

SEC("tp_btf/sched_wakeup_new")
int BPF_PROG(on_start, struct task_struct *task)
{
	struct task_struct *current = (void *)bpf_get_current_task_btf();
	struct thread *it;

	if (recorded(task->tgid) && (it = thread(task->pid))) {
		it->woken = bpf_ktime_get_ns();
		it->waker = current->pid;
	}
	return 0;
}

SEC("tp_btf/sched_process_fork")
int BPF_PROG(on_fork, struct task_struct *parent, struct task_struct *child)
{
	__u32 from = parent->tgid, to = child->tgid;
	struct process *process = bpf_map_lookup_elem(&processes, &from);
	struct process value = {};

	if (!process || from == to)
		return 0;
	value.role = process->role == RECORDED ? RECORDED : FORKED;
	value.began = bpf_ktime_get_ns();
	bpf_map_update_elem(&processes, &to, &value, BPF_ANY);
	return 0;
}

SEC("tp_btf/sched_process_exec")
int BPF_PROG(on_exec, struct task_struct *task)
{
	__u32 tgid = task->tgid, forked;
	struct process *process = bpf_map_lookup_elem(&processes, &tgid);
	__u64 now = bpf_ktime_get_ns();
	struct event *event;
	struct thread *it;

	if (!process || process->role == PARENT)
		return 0;
	forked = process->role == FORKED;
	process->began = now;
	process->role = RECORDED;
	event = bpf_ringbuf_reserve(&events, HEAD_BYTES, 0);
	if (!event) {
		__sync_fetch_and_add(&state.lost, 1);
	} else {
		describe(event, EXEC, task, now);
		bpf_ringbuf_submit(event, BPF_RB_NO_WAKEUP);
	}
	if (forked && (it = thread(task->pid)))
		it->entered = now;
	return 0;
}

SEC("tp_btf/sched_process_free")
int BPF_PROG(on_free, struct task_struct *task)
{
	__u32 tgid = task->tgid;

	if (task->pid == task->tgid)
		bpf_map_delete_elem(&processes, &tgid);
	return 0;
}

SEC("perf_event")
int on_sample(struct bpf_perf_event_data *ctx)
{
	struct task_struct *task = (void *)bpf_get_current_task_btf();
	__u32 one = 1;
	struct event *event;

	if (!recorded(task->tgid))
		return 0;
	event = bpf_map_lookup_elem(&scratch, &one);
	if (!event)
		return 0;
	describe(event, SAMPLE, task, bpf_ktime_get_ns());
	send_with_stacks(ctx, event);
	return 0;
}

static __always_inline int mark(void *ctx, __u32 kind)
{
	struct task_struct *task = (void *)bpf_get_current_task_btf();
	struct event *event;

	if (!recorded(task->tgid))
		return 0;
	event = bpf_ringbuf_reserve(&events, HEAD_BYTES, 0);
	if (!event) {
		__sync_fetch_and_add(&state.lost, 1);
		return 0;
	}
	describe(event, kind, task, bpf_ktime_get_ns());
	event->state = bpf_get_attach_cookie(ctx);
	bpf_ringbuf_submit(event, BPF_RB_NO_WAKEUP);
	return 0;
}

SEC("uprobe")
int on_begin(struct pt_regs *ctx)
{
	return mark(ctx, BEGIN);
}

SEC("uretprobe")
int on_end(struct pt_regs *ctx)
{
	return mark(ctx, END);
}

char LICENSE[] SEC("license") = "GPL";
