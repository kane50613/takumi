//! One Rayon pool per process. Each task sends warnings to its own N-API environment.
//! Join the workers before Windows ExitProcess can terminate them mid-render (#763).

use std::{
  cell::RefCell,
  sync::{Arc, Mutex, OnceLock, PoisonError, Weak},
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

static SHARED: Mutex<Weak<Workers>> = Mutex::new(Weak::new());

struct Workers {
  pool: Option<ThreadPool>,
  handles: Vec<JoinHandle<()>>,
}

impl Drop for Workers {
  fn drop(&mut self) {
    drop(self.pool.take());
    for handle in self.handles.drain(..) {
      let _ = handle.join();
    }
  }
}

pub(crate) struct Pool {
  print: PrintWarning,
  workers: OnceLock<Arc<Workers>>,
}

impl Pool {
  /// Keep the console alive until this environment finishes its last task.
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

  fn workers(&self) -> Option<&Workers> {
    if let Some(workers) = self.workers.get() {
      return Some(workers);
    }
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    let workers = match shared.upgrade() {
      Some(workers) => workers,
      None => {
        let workers = Arc::new(Self::build()?);
        *shared = Arc::downgrade(&workers);
        workers
      }
    };
    Some(self.workers.get_or_init(|| workers))
  }

  fn build() -> Option<Workers> {
    let mut handles = Vec::new();
    let pool = ThreadPoolBuilder::new()
      .stack_size(RENDER_STACK_SIZE)
      .spawn_handler(|thread| {
        let mut builder = Builder::new();
        if let Some(name) = thread.name() {
          builder = builder.name(name.to_owned());
        }
        if let Some(size) = thread.stack_size() {
          builder = builder.stack_size(size);
        }
        handles.push(builder.spawn(|| thread.run())?);
        Ok(())
      })
      .build()
      .ok()?;

    Some(Workers {
      pool: Some(pool),
      handles,
    })
  }

  /// The cleanup hook owns the pool. Only work still running holds another strong reference.
  fn shutdown(mut pool: Arc<Self>) {
    loop {
      match Arc::try_unwrap(pool) {
        Ok(_) => return,
        Err(shared) => {
          pool = shared;
          yield_now();
        }
      }
    }
  }

  /// Bind the console for the duration of the task, including a retry after a build failure.
  pub(crate) fn install<R: Send>(
    self: &Arc<Self>,
    op: impl FnOnce() -> Result<R> + Send,
  ) -> Result<R> {
    let run = || {
      struct Restore(Weak<Pool>);
      impl Drop for Restore {
        fn drop(&mut self) {
          CURRENT.set(std::mem::take(&mut self.0));
        }
      }
      let _restore = Restore(CURRENT.replace(Arc::downgrade(self)));
      op()
    };
    match self.workers().and_then(|workers| workers.pool.as_ref()) {
      Some(pool) => pool.install(run),
      None => run(),
    }
  }
}
