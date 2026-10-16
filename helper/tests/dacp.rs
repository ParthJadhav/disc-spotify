// Linux host integration target: includes the production DACP module unchanged.
use std::sync::atomic::AtomicBool;
static CANCEL: AtomicBool = AtomicBool::new(false);
#[path = "../src/dacp.rs"]
mod dacp;
