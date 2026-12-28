//! Lo que tiene que esperar a que el editor mande un esquema. Todo pasa en un solo hilo: tras cada mensaje
//! se da una vuelta a lo pendiente.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

pub type Task = Pin<Box<dyn Future<Output = ()>>>;

/// Resultado que llegara mas tarde y que pueden esperar varios.
pub struct Slot<T>(Rc<RefCell<Option<T>>>);

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Slot(self.0.clone())
    }
}

impl<T: Clone> Slot<T> {
    pub fn empty() -> Self {
        Slot(Rc::new(RefCell::new(None)))
    }

    pub fn filled(value: T) -> Self {
        Slot(Rc::new(RefCell::new(Some(value))))
    }

    pub fn get(&self) -> Option<T> {
        self.0.borrow().clone()
    }

    pub async fn wait(&self) -> T {
        std::future::poll_fn(|_| self.get().map_or(Poll::Pending, Poll::Ready)).await
    }
}

#[derive(Default)]
pub struct Tasks {
    new: RefCell<Vec<Task>>,
    waiting: RefCell<Vec<Task>>,
    /// Algo termino o se empezo en esta vuelta: puede haber quien lo esperase.
    progress: Cell<bool>,
}

impl Tasks {
    pub fn spawn(&self, task: impl Future<Output = ()> + 'static) {
        self.new.borrow_mut().push(Box::pin(task));
        self.progress.set(true);
    }

    pub fn fill<T>(&self, slot: &Slot<T>, value: T) {
        *slot.0.borrow_mut() = Some(value);
        self.progress.set(true);
    }

    pub fn is_idle(&self) -> bool {
        self.new.borrow().is_empty() && self.waiting.borrow().is_empty()
    }

    pub fn run(&self) {
        let mut context = Context::from_waker(Waker::noop());
        while self.progress.take() {
            let mut waiting = self.waiting.take();
            waiting.append(&mut self.new.borrow_mut());
            waiting.retain_mut(|task| {
                // Un fallo en una peticion no debe llevarse por delante a las demas.
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    task.as_mut().poll(&mut context).is_pending()
                }))
                .unwrap_or(false)
            });
            self.waiting.borrow_mut().append(&mut waiting);
        }
    }
}
