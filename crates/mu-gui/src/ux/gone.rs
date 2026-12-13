//! The one way to drop an error that only means "the other end is gone": a view, tile or window closed while work was
//! in flight, or a channel's receiver dropped. Each function takes the call itself, so the error it discards can only
//! be that one: GPUI's `update` fails only when the entity or window is released, a channel send only when the
//! receiver is dropped. Any other failure is surfaced, or allowed on its line with its own reason.

use gpui::{AnyView, AnyWindowHandle, App, AppContext, Context, Render, WeakEntity, Window, WindowHandle};
use tokio::sync::mpsc::error::SendError;

/// `weak.update(cx, f)`; nothing is left to update when the entity is released.
pub fn update<T: 'static, C: AppContext, R>(
    weak: &WeakEntity<T>,
    cx: &mut C,
    f: impl FnOnce(&mut T, &mut Context<T>) -> R,
) {
    drop(weak.update(cx, f));
}

/// `weak.update_in(cx, f)`; nothing is left to update when the entity is released or its window closed.
pub fn update_in<T: 'static, C: AppContext, R>(
    weak: &WeakEntity<T>,
    cx: &mut C,
    f: impl FnOnce(&mut T, &mut Window, &mut Context<T>) -> R,
) {
    drop(weak.update_in(cx, f));
}

/// `handle.update(cx, f)`; nothing is left to update when the window is closed.
pub fn window<V: Render + 'static, C: AppContext, R>(
    handle: &WindowHandle<V>,
    cx: &mut C,
    f: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> R,
) {
    drop(handle.update(cx, f));
}

/// Updates a window without knowing the type of its root view.
pub fn any_window<R>(handle: AnyWindowHandle, cx: &mut App, f: impl FnOnce(AnyView, &mut Window, &mut App) -> R) {
    drop(cx.update_window(handle, f));
}

/// A send on an unbounded channel; it fails only when the receiver is dropped, and then no one is left to tell.
pub fn send<T>(sent: Result<(), SendError<T>>) {
    drop(sent);
}

/// A reply on a oneshot channel; it fails (handing the value back) only when the asker stopped waiting.
pub fn reply<T>(sent: Result<(), T>) {
    drop(sent);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::{mpsc, oneshot};

    #[test]
    fn a_send_to_a_dropped_receiver_is_dropped_quietly() {
        let (tx, rx) = mpsc::unbounded_channel::<u8>();
        drop(rx);
        send(tx.send(1));
        let (tx, rx) = oneshot::channel::<u8>();
        drop(rx);
        reply(tx.send(1));
    }
}
