use super::{
    Hangup,
    interrupt_count,
    kernel_gave_it_to_the_child,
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

/// A signal taken after a hangup does not hide it: the terminal is still
/// gone, and the group wait must keep its hangup deadline.
#[test]
fn a_later_signal_keeps_the_hangup() {
    let hangup = Hangup::new();
    hangup.record(libc::SIGHUP);
    hangup.record(libc::SIGTERM);

    assert!(hangup.taken());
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
