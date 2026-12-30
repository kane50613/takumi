//! Takumi's warnings, printed with `console.warn` on the JS thread.

use std::ptr;

use napi::{Env, bindgen_prelude::*, sys};
use takumi_bindings_common::warning::{print, report};
use takumi_core::diagnostics::{Warning, Warnings};

use crate::pool::{caught, install};

/// A render run by the owning N-API task, with its own receiver.
pub trait Work: Send {
  /// The result that crosses the worker boundary.
  type Output: Send + 'static;
  /// The JavaScript result.
  type JsValue: ToNapiValue + TypeName;
  /// Compute on the worker.
  fn compute(&mut self) -> Result<Self::Output>;
  /// Convert on the calling thread.
  fn resolve(&mut self, env: Env, output: Self::Output) -> Result<Self::JsValue>;
}

type Receiver = FunctionRef<FnArgs<(String, String)>, ()>;

/// Runs a [`Work`] and carries its warnings from the pool back to the JS thread. It is the one
/// [`Task`] here, so nothing a work does on either thread unwinds into Node.
pub struct Reported<T> {
  task: T,
  receiver: Option<Receiver>,
  /// The list the task holds too.
  warnings: Warnings,
}

fn deliver(env: &Env, receiver: Option<&Receiver>, warnings: Vec<Warning>) {
  let Some(receiver) = receiver else {
    print(warnings, |message| {
      let _ = console_warn(env, message);
    });
    return;
  };
  if let Ok(callback) = receiver.borrow_back(env) {
    report(warnings, &mut |code, message| {
      let _ = callback.call((code.to_owned(), message).into());
    });
  }
}

impl<T: Work> Reported<T> {
  pub(crate) fn start(
    env: Env,
    options: Option<Object>,
    signal: Option<AbortSignal>,
    read: impl FnOnce(&Warnings) -> Result<T>,
  ) -> Result<AsyncTask<Self>> {
    let receiver: Option<Receiver> = match options {
      Some(options) => options.get_named_property("reportWarning")?,
      None => None,
    };
    let warnings = Warnings::default();
    let task = read(&warnings);

    deliver(&env, receiver.as_ref(), warnings.take());
    let task = task?;
    Ok(AsyncTask::with_optional_signal(
      Self {
        task,
        receiver,
        warnings,
      },
      signal,
    ))
  }

  fn flush(&mut self, env: &Env) {
    deliver(env, self.receiver.as_ref(), self.warnings.take());
  }
}

impl<T: Work> Task for Reported<T> {
  type Output = T::Output;
  type JsValue = T::JsValue;

  fn compute(&mut self) -> Result<Self::Output> {
    install(|| self.task.compute())
  }

  fn resolve(&mut self, env: Env, output: Self::Output) -> Result<Self::JsValue> {
    caught(|| {
      self.flush(&env);
      self.task.resolve(env, output)
    })
  }

  fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
    caught(|| {
      self.flush(&env);
      Err(error)
    })
  }
}

fn console_warn(env: &Env, message: String) -> Result<()> {
  let console: Object = env.get_global()?.get_named_property("console")?;
  let warn: Function<String, Unknown> = console.get_named_property("warn")?;

  if let Err(error) = warn.apply(console, message) {
    let mut exception = ptr::null_mut();

    // SAFETY: `env` is the live environment of this JS thread, where the failed call left its
    // exception pending.
    unsafe { sys::napi_get_and_clear_last_exception(env.raw(), &mut exception) };

    return Err(error);
  }

  Ok(())
}
