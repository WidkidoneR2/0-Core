// zero-sandbox seccomp module
// INT-125 — Syscall filtering via seccompiler BPF
// INT-381: the syscall numbers below are x86_64. The filter refuses on any
// other architecture rather than applying the wrong numbers.

use seccompiler::{BpfProgram, SeccompAction, SeccompFilter, SeccompRule};
use std::collections::BTreeMap;

/// The only architecture whose syscall numbers this filter knows.
pub fn supported_arch(arch: &str) -> Option<seccompiler::TargetArch> {
    match arch {
        "x86_64" => Some(seccompiler::TargetArch::x86_64),
        _ => None,
    }
}

/// Build a BPF seccomp filter blocking dangerous syscalls
pub fn build_filter(strict: bool) -> Option<BpfProgram> {
    build_filter_for(std::env::consts::ARCH, strict)
}

pub fn build_filter_for(arch: &str, strict: bool) -> Option<BpfProgram> {
    let target_arch = supported_arch(arch)?;

    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();

    // Syscall numbers for x86_64 — block dangerous ones
    let basic_blocked: &[i64] = &[
        175, // init_module
        313, // finit_module
        176, // delete_module
        169, // reboot
        246, // kexec_load
        320, // kexec_file_load
    ];

    let strict_blocked: &[i64] = &[
        101, // ptrace
        165, // mount
        166, // umount2
    ];

    for &syscall in basic_blocked {
        rules.insert(syscall, vec![]);
    }

    if strict {
        for &syscall in strict_blocked {
            rules.insert(syscall, vec![]);
        }
    }

    let filter = SeccompFilter::new(
        rules,
        SeccompAction::Allow,
        SeccompAction::KillProcess,
        target_arch,
    )
    .ok()?;

    filter.try_into().ok()
}

pub fn apply_filter(strict: bool) -> Result<(), String> {
    let arch = std::env::consts::ARCH;
    if supported_arch(arch).is_none() {
        return Err(format!("seccomp is only supported on x86_64, not {}", arch));
    }
    let filter =
        build_filter(strict).ok_or_else(|| "Failed to build seccomp filter".to_string())?;
    seccompiler::apply_filter(&filter).map_err(|e| format!("Failed to apply seccomp filter: {}", e))
}

#[cfg(test)]
mod tests {
    #[test]
    fn int381_supported_arch_is_x86_64_only() {
        assert!(super::supported_arch("x86_64").is_some());
        assert!(super::supported_arch("aarch64").is_none());
        assert!(super::supported_arch("riscv64").is_none());
        assert!(super::supported_arch("x86").is_none());
        assert!(super::build_filter_for("aarch64", false).is_none());
        assert!(super::build_filter_for("x86_64", false).is_some());
    }
}
