//! A queue between the browser's event handlers and one waiting future.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::future::poll_fn;
use std::task::{Poll, Waker};

pub(crate) struct Queue<T> {
    items: RefCell<VecDeque<T>>,
    waiting: RefCell<Option<Waker>>,
}

impl<T> Default for Queue<T> {
    fn default() -> Self {
        Self {
            items: RefCell::default(),
            waiting: RefCell::default(),
        }
    }
}

impl<T> Queue<T> {
    pub(crate) fn push(&self, item: T) {
        self.items.borrow_mut().push_back(item);
        if let Some(waker) = self.waiting.borrow_mut().take() {
            waker.wake();
        }
    }

    pub(crate) async fn pop(&self) -> T {
        poll_fn(|context| {
            if let Some(item) = self.items.borrow_mut().pop_front() {
                return Poll::Ready(item);
            }
            self.waiting.replace(Some(context.waker().clone()));
            Poll::Pending
        })
        .await
    }

    /// Puts items back that were popped, before everything that has come since.
    pub(crate) fn restore(&self, items: Vec<T>) {
        let mut waiting = self.items.borrow_mut();
        items
            .into_iter()
            .rev()
            .for_each(|item| waiting.push_front(item));
    }

    /// Takes out what `take` accepts, and keeps the rest in order.
    pub(crate) fn extract<U>(&self, mut take: impl FnMut(&T) -> Option<U>) -> Vec<U> {
        let mut taken = Vec::new();
        self.items.borrow_mut().retain(|item| match take(item) {
            Some(value) => {
                taken.push(value);
                false
            }
            None => true,
        });
        taken
    }
}
