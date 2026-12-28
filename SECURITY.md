# Security Policy

## Privilege model

`aranicy` runs standalone for rule application and optionally pairs with
`aranicy-collectord` for dynamic nice bias:

- **`aranicy`** (GPL-2.0-or-later) owns only its minimal `sched_process_exec`
  BPF ringbuf (`crates/aranicy-events/`) and applies task policies, cgroups,
  and `/proc` inspection. Its unit (`contrib/ananicy.service`) bounds
  capabilities to `CAP_SYS_NICE`, `CAP_SYS_RESOURCE`, `CAP_DAC_OVERRIDE`,
  `CAP_SYS_PTRACE`, `CAP_BPF`, and `CAP_PERFMON`.
- **`aranicy-collectord`** (`aranicy-collector`, GPL-2.0-only) is an optional
  stats-only daemon that owns the scheduler-accounting BPF programs and runs
  with `CAP_BPF`, `CAP_PERFMON`, `CAP_SYS_ADMIN`, and `CAP_DAC_READ_SEARCH`
  (see `contrib/aranicy-collector.service`). It exposes
  `/run/aranicy/collector-stats.sock` (`scx_stats` per-task samples) for
  dynamic nice bias.

Match identity is derived from `/proc/<pid>/exe` first, falling back to
`basename(argv[0])` and kernel `comm` only when the executable path is
unreadable, to reduce spoofing via writable task names.

## Supported versions

| version | supported |
|---|---|
| Latest release | Yes |
| `main` branch | Yes |
| Older releases | No |

## Reporting a vulnerability

Do **not** open a public issue for security vulnerabilities.

Report privately via **GitHub Security Advisories** ("Report a vulnerability"
under the repository's **Security** tab). Include:

- A concise description of the issue and affected component (`aranicy`,
  `aranicy-collectord`, packaging, or rules/config handling).
- Steps to reproduce or a minimal proof of concept.
- The kernel version, package version, and relevant configuration.

Maintainers will acknowledge reports and coordinate remediation and disclosure.
