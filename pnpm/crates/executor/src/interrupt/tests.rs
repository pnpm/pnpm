use super::{
    Terminal,
    interrupt_count,
    kernel_gave_it_to_the_child,
    terminal_sent_it,
};
use pnpm_testing_utils::pending_signal::while_pending;

/// A delivery the kernel has queued but run no handler for counts as
/// arrived, so a script's exit read before the handler runs is still read
/// as one the user ended.
#[test]
fn a_pending_signal_counts_as_an_interrupt() {
    let before = interrupt_count();

    let while_queued = while_pending(libc::SIGHUP, interrupt_count);

    assert_eq!(while_queued, before + 1);
    assert_eq!(interrupt_count(), before);
}

/// One row of [`kernel_gave_it_to_the_child`]'s table, named for what it
/// varies from the one case where the kernel has already delivered the
/// signal: a child in pnpm's own process group, interrupted by the
/// terminal pnpm holds, after the child existed.
struct Case {
    what_differs: &'static str,
    missed_the_child: bool,
    target: i32,
    signal: libc::c_int,
    pnpm_holds_the_terminal: bool,
    kernel_delivered_it: bool,
}

/// The relay may skip a child only where the kernel has already signalled
/// it. Every departure from that one case leaves the child unsignalled,
/// and a relay that skips it leaves pnpm waiting for a script nothing
/// asked to stop.
#[test]
fn only_a_child_the_kernel_signalled_is_left_to_it() {
    let cases = [
        Case {
            what_differs: "nothing: the terminal signalled the group the child was in",
            missed_the_child: false,
            target: 4321,
            signal: libc::SIGINT,
            pnpm_holds_the_terminal: true,
            kernel_delivered_it: true,
        },
        Case {
            what_differs: "the child did not exist when pnpm took the signal",
            missed_the_child: true,
            target: 4321,
            signal: libc::SIGINT,
            pnpm_holds_the_terminal: true,
            kernel_delivered_it: false,
        },
        Case {
            what_differs: "the child leads a process group of its own",
            missed_the_child: false,
            target: -4321,
            signal: libc::SIGINT,
            pnpm_holds_the_terminal: true,
            kernel_delivered_it: false,
        },
        Case {
            what_differs: "the signal was a termination, which no terminal sends",
            missed_the_child: false,
            target: 4321,
            signal: libc::SIGTERM,
            pnpm_holds_the_terminal: true,
            kernel_delivered_it: false,
        },
        Case {
            what_differs: "pnpm holds no terminal, so only `kill` reached it",
            missed_the_child: false,
            target: 4321,
            signal: libc::SIGINT,
            pnpm_holds_the_terminal: false,
            kernel_delivered_it: false,
        },
    ];

    for case in cases {
        let delivered = kernel_gave_it_to_the_child(
            case.missed_the_child,
            case.target,
            case.signal,
            case.pnpm_holds_the_terminal,
        );
        assert_eq!(delivered, case.kernel_delivered_it, "{}", case.what_differs);
    }
}

/// A signal goes behind a child that shares pnpm's process group unless
/// the terminal sent it, since the terminal's reaches the script without
/// pnpm. A signal wrongly taken for the terminal's leaves the script
/// running, and one wrongly taken for `kill`'s signals it twice.
#[test]
fn only_an_interrupt_or_a_hangup_is_taken_for_the_terminals() {
    const FOREGROUND: Terminal = Terminal { held: true, present: true };
    const BACKGROUND: Terminal = Terminal { held: false, present: true };
    const GONE: Terminal = Terminal { held: false, present: false };
    let cases = [
        (libc::SIGINT, FOREGROUND, true, "Ctrl+C interrupts the foreground group"),
        (libc::SIGINT, BACKGROUND, false, "Ctrl+C does not reach a background group"),
        (libc::SIGINT, GONE, false, "no terminal is left to interrupt anything"),
        (libc::SIGHUP, FOREGROUND, true, "a closing terminal hangs up its foreground group"),
        (libc::SIGHUP, BACKGROUND, false, "a hangup of a background group came from `kill`"),
        (libc::SIGHUP, GONE, true, "the terminal that went away hung up"),
        (libc::SIGTERM, FOREGROUND, false, "no terminal sends a termination"),
        (libc::SIGTERM, BACKGROUND, false, "no terminal sends a termination"),
        (libc::SIGTERM, GONE, false, "no terminal sends a termination"),
    ];

    for (signal, terminal, from_the_terminal, why) in cases {
        assert_eq!(terminal_sent_it(signal, terminal), from_the_terminal, "{why}");
    }
}
