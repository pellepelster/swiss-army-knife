//! the signals that end a program: Ctrl-C, and on unix also a termination and a hangup. A signal the
//! program was started to ignore stays ignored (`nohup`, a job in the background): a handler of
//! tokio would undo that

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

#[cfg(unix)]
use tokio::signal::unix::{SignalKind, signal};

/// the signals that end a program, on unix
#[cfg(unix)]
const ENDING: [SignalKind; 3] = [
    SignalKind::interrupt(),
    SignalKind::terminate(),
    SignalKind::hangup(),
];

/// each signal that ends the program, the ignored ones left out, as one message; none at all when
/// all of them are ignored. Called in a runtime of tokio with its signals enabled
#[cfg(unix)]
pub fn listen() -> std::io::Result<UnboundedReceiver<()>> {
    listen_to(&ENDING)
}

#[cfg(windows)]
pub fn listen() -> std::io::Result<UnboundedReceiver<()>> {
    let (sender, receiver) = unbounded_channel();
    let mut signals = tokio::signal::windows::ctrl_c()?;
    tokio::spawn(async move { while signals.recv().await.is_some() && sender.send(()).is_ok() {} });
    Ok(receiver)
}

#[cfg(unix)]
fn listen_to(kinds: &[SignalKind]) -> std::io::Result<UnboundedReceiver<()>> {
    let (sender, receiver) = unbounded_channel();
    for kind in kinds.iter().filter(|kind| !ignored(kind.as_raw_value())) {
        let mut signals = signal(*kind)?;
        let sender = sender.clone();
        tokio::spawn(
            async move { while signals.recv().await.is_some() && sender.send(()).is_ok() {} },
        );
    }
    Ok(receiver)
}

/// whether the program was started to ignore the signal; a handler would undo that
#[cfg(unix)]
pub fn ignored(signal: libc::c_int) -> bool {
    // SAFETY: sigaction without a new action only writes the one there is into `action`, for which
    // zeros are a valid value
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        libc::sigaction(signal, std::ptr::null(), &mut action) == 0
            && action.sa_sigaction == libc::SIG_IGN
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::Duration;

    /// sets the action of `signal`, gives the one before
    fn set(signal: libc::c_int, action: libc::sighandler_t) -> libc::sighandler_t {
        // SAFETY: SIG_IGN and SIG_DFL, or what was there before, are valid actions
        unsafe { libc::signal(signal, action) }
    }

    #[test]
    fn a_signal_set_to_be_ignored_is_ignored_the_default_one_is_not() {
        let before = set(libc::SIGUSR1, libc::SIG_IGN);
        assert!(ignored(libc::SIGUSR1));
        set(libc::SIGUSR1, libc::SIG_DFL);
        assert!(!ignored(libc::SIGUSR1));
        set(libc::SIGUSR1, before);
    }

    #[tokio::test]
    async fn an_ignored_signal_stays_ignored_the_others_are_listened_to() {
        // signals that do no harm: the window changed, and one the test ignores
        let before = set(libc::SIGUSR2, libc::SIG_IGN);
        let mut signals =
            listen_to(&[SignalKind::window_change(), SignalKind::user_defined2()]).unwrap();
        assert!(ignored(libc::SIGUSR2));
        // SAFETY: raise only sends a signal to this thread
        unsafe { libc::raise(libc::SIGUSR2) };
        let nothing = tokio::time::timeout(Duration::from_millis(200), signals.recv()).await;
        assert!(nothing.is_err());
        unsafe { libc::raise(libc::SIGWINCH) };
        let listened = tokio::time::timeout(Duration::from_secs(5), signals.recv()).await;
        assert_eq!(listened, Ok(Some(())));
        set(libc::SIGUSR2, before);
    }

    #[tokio::test]
    async fn nothing_comes_when_all_signals_are_ignored() {
        let mut signals = listen_to(&[]).unwrap();
        assert_eq!(signals.recv().await, None);
    }
}
