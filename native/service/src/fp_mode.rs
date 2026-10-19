//! Fail closed before starting workers when a hard-float process has wrong FP state.
#[cfg(any(test, all(target_arch = "mips", target_feature = "fp64")))]
fn validate(mode: i32, fcsr: u32) -> Result<(), &'static str> {
    if mode < 0 { return Err("PR_GET_FP_MODE failed"); }
    if mode & 1 == 0 { return Err("PR_GET_FP_MODE lacks PR_FP_MODE_FR (FR=1 required)"); }
    if fcsr & (1 << 18) == 0 { return Err("FCSR NAN2008 bit 18 is clear"); }
    Ok(())
}

pub fn check() {
    #[cfg(all(target_arch = "mips", target_feature = "fp64"))]
    {
        unsafe extern "C" {
            fn disc_get_fp_mode() -> i32;
            fn disc_get_fcsr() -> u32;
        }
        let mode = unsafe { disc_get_fp_mode() };
        // Do not execute an FPU instruction after a failed prctl/FR check.
        let fcsr = if mode >= 0 && mode & 1 != 0 { unsafe { disc_get_fcsr() } } else { 0 };
        if let Err(reason) = validate(mode, fcsr) {
            // plain eprintln!: this file is shared with the audio helper, which has no librespot_core; it runs once,
            // before any worker, right before exit
            eprintln!("hard-float startup check failed: {reason}; fp_mode={mode}, fcsr={fcsr:#010x}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::validate;
    #[test]
    fn requires_fr_and_nan2008() {
        assert!(validate(-1, 1 << 18).is_err());
        assert!(validate(0, 1 << 18).is_err());
        assert!(validate(1, 0).is_err());
        assert!(validate(1, 1 << 18).is_ok());
        assert!(validate(3, (1 << 18) | 7).is_ok());
    }
}
