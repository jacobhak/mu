//! LLVM-compiled unwind boundary so `catch_unwind` works when callers use Cranelift in dev builds.

use std::any::Any;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::task::{Context, Poll};

/// Non-generic unwind boundary compiled in `mu-common` (LLVM) so a real LSDA catch pad exists on the stack.
#[inline(never)]
pub fn catch_dyn(f: &mut dyn FnMut()) -> Result<(), Box<dyn Any + Send + 'static>> {
    catch_unwind(AssertUnwindSafe(f))
}

/// Runs `f`, catching panics even when the caller crate is compiled with Cranelift.
pub fn catch<R>(f: impl FnOnce() -> R) -> Result<R, Box<dyn Any + Send + 'static>> {
    let mut f = Some(f);
    let mut out = None;
    catch_dyn(&mut || {
        if let Some(f) = f.take() {
            out = Some(f());
        }
    })?;
    Ok(out.expect("closure completed without panicking"))
}

/// Polls `future` across an LLVM unwind boundary, returning `Err(payload)` if polling panics.
pub fn catch_future<F: Future>(future: F) -> CatchFuture<F> {
    CatchFuture { future }
}

pub struct CatchFuture<F> {
    future: F,
}

impl<F: Future> Future for CatchFuture<F> {
    type Output = Result<F::Output, Box<dyn Any + Send + 'static>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // SAFETY: `future` is structurally pinned inside `CatchFuture` and never moved.
        let future = unsafe { self.map_unchecked_mut(|s| &mut s.future) };
        let mut future = Some(future);
        match catch(|| future.take().expect("polled once").poll(cx)) {
            Ok(Poll::Ready(v)) => Poll::Ready(Ok(v)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(e) => Poll::Ready(Err(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catch_returns_ok_value_and_err_on_panic() {
        assert_eq!(catch(|| 42).unwrap(), 42);
        let err = catch(|| panic!("boom")).unwrap_err();
        assert_eq!(err.downcast_ref::<&str>().copied(), Some("boom"));
    }
}
