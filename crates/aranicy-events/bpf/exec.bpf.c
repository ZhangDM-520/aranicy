// SPDX-License-Identifier: GPL-2.0-or-later
//
// Minimal CO-RE exec event producer for aranicy.
// Emits (pid, comm) for non-kthread execs via a BPF ring buffer so the daemon
// can apply rules directly without running aranicy-collectord.
#include <linux/bpf.h>
#include <stdbool.h>
#include <bpf/bpf_helpers.h>
#include <bpf/bpf_tracing.h>

#define TASK_COMM_LEN 16

/* PF_KTHREAD is a macro, absent from BTF (include/linux/sched.h). */
#ifndef PF_KTHREAD
#define PF_KTHREAD 0x00200000
#endif

/* Minimal CO-RE view: only the field we filter on is declared. */
struct task_struct {
	unsigned int flags;
} __attribute__((preserve_access_index));

struct exec_event {
	unsigned int pid;
	unsigned char comm_len;
	unsigned char pad[3];
	char comm[TASK_COMM_LEN];
};

struct {
	__uint(type, BPF_MAP_TYPE_RINGBUF);
	__uint(max_entries, 1 << 20);
} exec_events SEC(".maps");

char LICENSE[] SEC("license") = "GPL";

SEC("tp_btf/sched_process_exec")
int BPF_PROG(on_sched_process_exec, struct task_struct *p)
{
	if (!p || (p->flags & PF_KTHREAD) != 0)
		return 0;

	struct exec_event *e = bpf_ringbuf_reserve(&exec_events, sizeof(*e), 0);
	if (!e)
		return 0; /* overrun: never block the exec path */

	e->pid = (unsigned int)(bpf_get_current_pid_tgid() >> 32);
	e->comm_len = 0;
	e->pad[0] = e->pad[1] = e->pad[2] = 0;
	__builtin_memset(e->comm, 0, sizeof(e->comm));

	if (bpf_get_current_comm(e->comm, sizeof(e->comm)) >= 0) {
#pragma unroll
		for (int i = 0; i < TASK_COMM_LEN; i++) {
			if (e->comm[i] == '\0')
				break;
			e->comm_len = i + 1;
		}
	}

	bpf_ringbuf_submit(e, 0);
	return 0;
}
