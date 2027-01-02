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
	unsigned int flags;
	unsigned int __state;
	char comm[16];
} __attribute__((preserve_access_index));

struct vm_area_struct {
	unsigned long vm_flags;
} __attribute__((preserve_access_index));

#define DEPTH 127
#define STACK_BYTES (DEPTH * sizeof(__u64))
#define TASK_DEAD 0x80
#define VM_EXEC 0x4
#define PF_KTHREAD 0x00200000
#define TASK_INTERRUPTIBLE 0x1
#define EEXIST 17

enum kind {
	OUT = 1,    // left the CPU. `since` is when it had entered it, or 0.
	IN = 2,     // entered a CPU. `since` is when it became runnable, or 0,
	            // and `waker` the thread that made it so, or 0. if that
	            // one is not recorded, its name is where a stack is.
	SAMPLE = 3, // was on a CPU.
	EXEC = 4,   // the process runs another program from here on. `waker`
	            // is the id that the thread had before, if it changed.
	BEGIN = 5,  // entered the function of span number `state`. `since` is
	            // the stack pointer of its caller, and `seq` counts
	            // these and the next.
	END = 6,    // returned from it.
	MAP = 7,    // the process can run another file from here on.
	FOLLOW = 8, // the process is recorded from here on.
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
	__uint(max_entries, 65536);
	__uint(map_flags, BPF_F_NO_PREALLOC);
	__type(key, __u32);
	__type(value, struct process);
} processes SEC(".maps");

struct thread {
	__u64 entered;
	__u64 woken;
	__u32 seq;
	__u32 blocked;
	__u32 waker;
	__u32 marks;
	// the name of the waker, if it is not recorded.
	char stranger[16];
};

// the waker of a thread that something woke, but it is not known what.
#define SOMETHING (~0U)

struct {
	__uint(type, BPF_MAP_TYPE_HASH);
	__uint(max_entries, 262144);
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
	__uint(max_entries, 4);
	__type(key, __u32);
	__type(value, struct event);
} scratch SEC(".maps");

// the recorder reads the first two, by their places.
struct {
	// events that found the ring buffer full.
	__u64 lost;
	// processes that found no place in the map.
	__u64 left_out;
	// the recorder writes these: where the function is that serves soft
	// interrupts in the thread that held them off, and the one that
	// takes in the packets which this machine sent to itself.
	__u64 own[2];
	__u64 backlog[2];
	// and this: whether a process is recorded from when it wakes a
	// recorded one, or is woken by one.
	__u64 follow;
	__u64 last_bell;
} state = {};

static __always_inline int recorded(__u32 tgid)
{
	struct process *process = bpf_map_lookup_elem(&processes, &tgid);
	return process && process->role == RECORDED;
}

static __always_inline void ring_bell(struct event *event, int urgent)
{
	struct process *process;
	__u64 now = event->time;

	if (now < state.last_bell + MILLISECOND)
		return;
	// the address space of a process is read while it lives, and a short
	// life can be over before the recorder looks by itself.
	process = bpf_map_lookup_elem(&processes, &event->tgid);
	if (urgent || (process && now < process->began + 20 * MILLISECOND) ||
	    bpf_ringbuf_query(&events, BPF_RB_AVAIL_DATA) > EVENT_BYTES / 4) {
		state.last_bell = now;
		bpf_ringbuf_output(&bells, &now, sizeof(now), 0);
	}
}

static __always_inline void send(struct event *event, __u64 bytes)
{
	if (bpf_ringbuf_output(&events, event, bytes, BPF_RB_NO_WAKEUP))
		__sync_fetch_and_add(&state.lost, 1);
	ring_bell(event, 0);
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
	known = bpf_map_lookup_elem(&threads, &tid);
	if (!known)
		__sync_fetch_and_add(&state.lost, 1);
	return known;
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
		if (event->waker && it->stranger[0]) {
			__builtin_memcpy(event->stack, it->stranger,
					 sizeof(it->stranger));
			event->kernel_bytes = sizeof(it->stranger);
			send(event, HEAD_BYTES + sizeof(it->stranger));
		} else {
			send(event, HEAD_BYTES);
		}
	}
	return 0;
}

#ifdef __TARGET_ARCH_x86
// from 6.2 to 6.14 the count is a member of `pcpu_hot`, and before and
// after a variable of its own.
struct pcpu_hot {
	int preempt_count;
} __attribute__((preserve_access_index));

extern const struct pcpu_hot pcpu_hot __ksym __weak;
extern const int __preempt_count __ksym __weak;
#endif

static __always_inline int within(__u64 address, const __u64 *range)
{
	return address >= range[0] && address < range[1];
}

// the thread that wakes another here, or 0 where it is an interrupt, which
// has nothing to do with the thread that it interrupted.
static __always_inline __u32 waker(void *ctx, struct task_struct *current)
{
	int backlog = 0, i;
	struct event *room;
	__u32 three = 3;
	long bytes;

	__u32 count;

#ifdef __TARGET_ARCH_x86
	if (&__preempt_count)
		count = *(int *)bpf_this_cpu_ptr(&__preempt_count);
	else if (&pcpu_hot)
		count = ((struct pcpu_hot *)bpf_this_cpu_ptr(&pcpu_hot))->preempt_count;
	else
		return SOMETHING; // it is not known, and no thread is blamed.
#else
	count = BPF_CORE_READ(current, thread_info.preempt.count);
#endif
	// hardirqs and NMIs.
	if (count & 0x00ff0000)
		return 0;
	// a softirq that is served. 0x200 is added where they are held off.
	if (!(count & 0x100))
		return current->pid;
	// most softirqs are served after a hardirq, but what a thread sends
	// over the loopback device arrives in one that it serves itself. it
	// serves all that is due on its CPU there, as timers and disks. only
	// packets of this machine come through the backlog.
	room = bpf_map_lookup_elem(&scratch, &three);
	if (!room)
		return 0;
	bytes = bpf_get_stack(ctx, room->stack, 64 * sizeof(__u64), 0);
	for (i = 0; i < 64 && i * (long)sizeof(__u64) < bytes; i++) {
		if (within(room->stack[i], state.backlog))
			backlog = 1;
		else if (backlog && within(room->stack[i], state.own))
			return current->pid;
	}
	return 0;
}

static __always_inline void wake(struct thread *it)
{
	if (it->blocked && !it->woken)
		it->woken = bpf_ktime_get_ns();
}

// Records the process of a thread from now on. `woken` is the thread that
// is woken, by this one or as this one.
static __always_inline void follow(struct task_struct *task,
				   struct task_struct *woken)
{
	struct process value = { .role = RECORDED, .began = bpf_ktime_get_ns() };
	__u32 tgid = task->tgid, three = 3;
	struct event *event;
	long error;

	// a wait that no signal can end is for a lock or a page of the
	// kernel. programs that have nothing to do with each other share
	// those. the first process has a part in everything.
	if (!state.follow || !(woken->__state & TASK_INTERRUPTIBLE) ||
	    (task->flags & PF_KTHREAD) || tgid == 1)
		return;
	// the recorder is in the map, and is not to record itself.
	if (bpf_map_lookup_elem(&processes, &tgid))
		return;
	error = bpf_map_update_elem(&processes, &tgid, &value, BPF_NOEXIST);
	if (error) {
		// else another CPU was faster.
		if (error != -EEXIST)
			__sync_fetch_and_add(&state.left_out, 1);
		return;
	}
	event = bpf_map_lookup_elem(&scratch, &three);
	if (event) {
		describe(event, FOLLOW, task, bpf_ktime_get_ns());
		send(event, HEAD_BYTES);
	}
}

// runs in the thread that wakes the other. sched_wakeup can run on the
// CPU that the other will be on.
SEC("tp_btf/sched_waking")
int BPF_PROG(on_waking, struct task_struct *task)
{
	struct task_struct *current = (void *)bpf_get_current_task_btf();
	__u32 tid = task->pid;
	struct thread *it = bpf_map_lookup_elem(&threads, &tid);

	if (!it) {
		// what it does now is for the thread that wakes it here.
		if (state.follow && !recorded(task->tgid) &&
		    recorded(current->tgid) &&
		    waker(ctx, current) == current->pid)
			follow(task, task);
		// it has waited since before it was recorded.
		if (!recorded(task->tgid) || !(it = thread(tid)))
			return 0;
		it->blocked = 1;
	}
	it->waker = waker(ctx, current);
	it->stranger[0] = 0;
	if (it->waker && it->waker != SOMETHING && !recorded(current->tgid)) {
		bpf_probe_read_kernel(it->stranger, sizeof(it->stranger),
				      current->comm);
		if (!it->stranger[0])
			it->stranger[0] = '?';
		// too late for this wait, but not for the next one.
		if (recorded(task->tgid))
			follow(current, task);
	}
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
	if (bpf_map_update_elem(&processes, &to, &value, BPF_ANY))
		__sync_fetch_and_add(&state.left_out, 1);
	return 0;
}

SEC("tp_btf/sched_process_exec")
int BPF_PROG(on_exec, struct task_struct *task, int old_pid)
{
	__u32 tgid = task->tgid, old = old_pid, forked;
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
		event->waker = old == tgid ? 0 : old;
		bpf_ringbuf_submit(event, BPF_RB_NO_WAKEUP);
	}
	if (old != tgid) {
		// another thread than the first runs the program. it has the
		// id of the first from now on.
		struct thread fresh = { .entered = now };

		bpf_map_delete_elem(&threads, &old);
		bpf_map_update_elem(&threads, &tgid, &fresh, BPF_ANY);
	} else if (forked && (it = thread(task->pid))) {
		it->entered = now;
	}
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

// the address space of a process has other files in it from now on.
SEC("kprobe/perf_event_mmap")
int BPF_KPROBE(on_map, struct vm_area_struct *vma)
{
	struct task_struct *task = (void *)bpf_get_current_task_btf();
	__u32 two = 2;
	struct event *event = bpf_map_lookup_elem(&scratch, &two);

	if (!event || !recorded(task->tgid) ||
	    !(BPF_CORE_READ(vma, vm_flags) & VM_EXEC))
		return 0;
	describe(event, MAP, task, bpf_ktime_get_ns());
	if (bpf_ringbuf_output(&events, event, HEAD_BYTES, BPF_RB_NO_WAKEUP))
		__sync_fetch_and_add(&state.lost, 1);
	ring_bell(event, 1);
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

static __always_inline int mark(struct pt_regs *ctx, __u32 kind)
{
	struct task_struct *task = (void *)bpf_get_current_task_btf();
	struct event *event;
	struct thread *it;

	if (!recorded(task->tgid) || !(it = thread(task->pid)))
		return 0;
	it->marks++;
	event = bpf_ringbuf_reserve(&events, HEAD_BYTES, 0);
	if (!event) {
		__sync_fetch_and_add(&state.lost, 1);
		return 0;
	}
	describe(event, kind, task, bpf_ktime_get_ns());
	event->state = bpf_get_attach_cookie(ctx);
	event->seq = it->marks;
	event->since = PT_REGS_SP(ctx);
#ifdef __TARGET_ARCH_x86
	// the call put the address to return to on the stack.
	if (kind == BEGIN)
		event->since += 8;
#endif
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
