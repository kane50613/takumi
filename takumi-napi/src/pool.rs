//! An owned Rayon pool per N-API environment. Its workers share the environment's console and
//! must exit before teardown. Detached workers still running at Windows ExitProcess can fault
//! with 0xC0000005 (#763).

use std::{
  cell::RefCell,
  sync::{Arc, OnceLock, Weak},
  thread::{Builder, JoinHandle, yield_now},
};

use napi::{Env, Result, threadsafe_function::ThreadsafeFunctionCallMode};
use rayon::{ThreadPool, ThreadPoolBuilder};
use takumi_bindings_common::warning::WarningLog;
use takumi_core::layout::node::RENDER_STACK_SIZE;

use crate::warning::{PrintWarning, printer};

thread_local! {
  static CURRENT: RefCell<Weak<Pool>> = const { RefCell::new(Weak::new()) };
}

type Workers = (ThreadPool, Vec<JoinHandle<()>>);

pub(crate) struct Pool {
  print: PrintWarning,
  workers: OnceLock<Option<Workers>>,
}

impl Pool {
  /// The JS thread and all workers of its pool log through the same JS function.
  pub(crate) fn register(env: &Env) -> Result<Weak<Self>> {
    if let Some(pool) = CURRENT.with_borrow(Weak::upgrade) {
      return Ok(Arc::downgrade(&pool));
    }

    let pool = Arc::new(Self {
      print: printer(env)?,
      workers: OnceLock::new(),
    });
    let owner = Arc::downgrade(&pool);
    env.add_env_cleanup_hook(pool, Self::shutdown)?;
    CURRENT.set(owner.clone());
    WarningLog::install(Self::send);
    Ok(owner)
  }

  fn send(message: String) {
    if let Some(pool) = CURRENT.with_borrow(Weak::upgrade) {
      pool
        .print
        .call(message, ThreadsafeFunctionCallMode::NonBlocking);
    }
  }

  fn build(self: &Arc<Self>) -> Option<Workers> {
    let owner = Arc::downgrade(self);
    let mut handles = Vec::new();
    let pool = ThreadPoolBuilder::new()
      .stack_size(RENDER_STACK_SIZE)
      .spawn_handler(|thread| {
        let owner = owner.clone();
        let mut builder = Builder::new();
        if let Some(name) = thread.name() {
          builder = builder.name(name.to_owned());
        }
        if let Some(size) = thread.stack_size() {
          builder = builder.stack_size(size);
        }
        handles.push(builder.spawn(move || {
          CURRENT.set(owner);
          thread.run();
        })?);
        Ok(())
      })
      .build()
      .ok()?;

    Some((pool, handles))
  }

  /// The cleanup hook owns the pool. Only work still running holds another strong reference.
  fn shutdown(mut pool: Arc<Self>) {
    loop {
      match Arc::try_unwrap(pool) {
        Ok(pool) => {
          if let Some(Some((workers, handles))) = pool.workers.into_inner() {
            drop(workers);
            for handle in handles {
              let _ = handle.join();
            }
          }
          return;
        }
        Err(shared) => {
          pool = shared;
          yield_now();
        }
      }
    }
  }

  /// Runs the task and its nested Rayon work on the workers of the calling environment.
  pub(crate) fn install<R: Send>(
    self: &Arc<Self>,
    op: impl FnOnce() -> Result<R> + Send,
  ) -> Result<R> {
    if let Some((workers, _)) = self.workers.get_or_init(|| self.build()) {
      return workers.install(op);
    }

    let previous = CURRENT.replace(Arc::downgrade(self));
    let output = op();
    CURRENT.set(previous);
    output
  }
}
