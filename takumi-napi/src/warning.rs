//! Takumi's warnings, printed with `console.warn` on the JS thread.

use napi::{Env, bindgen_prelude::*, sys, threadsafe_function::ThreadsafeFunction};
use std::ptr;

/// Calls into the JS thread with a warning, without keeping its event loop alive.
pub(crate) type PrintWarning = ThreadsafeFunction<String, (), String, Status, false, true>;

/// The JS function that prints warnings in this environment.
pub(crate) fn printer(env: &Env) -> Result<PrintWarning> {
  env
    .create_function_from_closure("printTakumiWarning", |ctx| {
      // A `console.warn` that throws must not fail the render that logged the warning.
      let _ = console_warn(ctx.env, ctx.first_arg()?);

      Ok(())
    })?
    .build_threadsafe_function()
    .weak::<true>()
    .callee_handled::<false>()
    .build()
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
