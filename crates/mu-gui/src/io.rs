//! The app's one I/O thread. The attach machinery of mu-front is `!Send` and wants a current-thread runtime, so every
//! connection (a session's, an observer's, a host process's) runs on this thread as a task of its own with a
//! `LocalSet` of its own: the thread count stays constant however many agents the list shows (DESIGN.md, "Threads").
//! A connection never blocks: it awaits its socket, its commands and its host calls.
use std::sync::OnceLock;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::LocalSet;

type Job = Box<dyn FnOnce() + Send>;

static IO: OnceLock<Result<UnboundedSender<Job>, String>> = OnceLock::new();

fn start() -> Result<UnboundedSender<Job>, String> {
    let rt = mu_base::runtime::current_thread_runtime().map_err(|e| format!("cannot start the I/O runtime: {e}"))?;
    let (jobs, mut rx) = unbounded_channel::<Job>();
    std::thread::Builder::new()
        .name("mu-io".into())
        .spawn(move || {
            LocalSet::new().block_on(&rt, async move {
                while let Some(job) = rx.recv().await {
                    job();
                }
            })
        })
        .map_err(|e| format!("cannot start the I/O thread: {e}"))?;
    Ok(jobs)
}

/// Runs `connection` on the I/O thread, started on first use. The future runs in a `LocalSet` of its own, which is
/// dropped when it ends, so the tasks it spawned (with `spawn_local`) do not outlive it.
pub fn connect<F>(connection: impl FnOnce() -> F + Send + 'static) -> std::io::Result<()>
where
    F: std::future::Future<Output = ()> + 'static,
{
    let jobs = IO.get_or_init(start).as_ref().map_err(|e| std::io::Error::other(e.clone()))?;
    let job: Job = Box::new(move || {
        tokio::task::spawn_local(async move {
            let local = LocalSet::new();
            local.run_until(connection()).await;
        });
    });
    jobs.send(job).map_err(|_| std::io::Error::other("the I/O thread has ended"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connections_share_one_thread_and_each_ends_with_its_tasks() {
        let (tx, mut rx) = unbounded_channel::<(String, usize)>();
        for n in 0..3 {
            let tx = tx.clone();
            connect(move || async move {
                let name = std::thread::current().name().unwrap_or("").to_string();
                let (done_tx, done) = tokio::sync::oneshot::channel();
                tokio::task::spawn_local(async move {
                    let _ = done_tx.send(());
                });
                let _ = done.await;
                let _ = tx.send((name, n));
            })
            .unwrap();
        }
        drop(tx);
        let rt = mu_base::runtime::current_thread_runtime().unwrap();
        let got = rt.block_on(async {
            let mut got = Vec::new();
            while let Some(m) = rx.recv().await {
                got.push(m);
            }
            got
        });
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|(name, _)| name == "mu-io"), "{got:?}");
    }
}
