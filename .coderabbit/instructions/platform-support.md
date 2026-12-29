---
id: platform-support
name: Platform support review
---

# Platform Support — Mandatory Review Policy

GitRun is a Linux-hosted server application with explicitly defined platform support boundaries. Every code review must evaluate platform compatibility, portability, security and runtime behavior against the supported environments.

## 1. Supported Platform Matrix

### Server operating systems
- Linux is the only supported Server host operating system.
- Windows is supported exclusively for remote-management clients and related tooling. Windows Server hosting is not supported.
- Android, Termux and Android-based proot environments are explicitly unsupported.

### Rust compilation targets
- `x86_64-unknown-linux-gnu`
- `aarch64-unknown-linux-gnu`
- `x86_64-unknown-linux-musl`
- `aarch64-unknown-linux-musl`

GNU/glibc and musl must be treated as distinct environments. Likewise, x86_64 and aarch64 must not be assumed to have identical runtime behavior.

### Init systems
- systemd
- OpenRC
- runit

Support is feature-specific. Do not assume that privileged services or service-management capabilities available under systemd are also available under OpenRC or runit.

### Package managers
- APT
- DNF
- Zypper
- Pacman
- APK
- XBPS
- Portage

Package availability does not automatically establish complete installation, upgrade, removal or runtime compatibility.

### Virtualization
- KVM/libvirt
- VirtualBox

Each hypervisor has its own runtime identity, permissions, service configuration and host requirements. They must be reviewed independently.

### Container workloads
Current Docker runner profiles and images retain Debian/x86_64-specific assumptions. Server compilation for ARM64 or musl does not imply Docker runner compatibility with those targets.

## 2. Authoritative Sources

Use the following repository resources as the primary sources of truth:
- `docs/PLATFORM_SUPPORT.md`
- `crates/gitrun-platform`
- Release workflows and build matrices
- Package definitions and installation scripts
- Runtime feature gates and platform-specific implementations

When these sources disagree, report the inconsistency instead of silently choosing one interpretation.

Do not infer support from a successful compilation, package build or isolated test.

## 3. Mandatory Review Requirements

1. **Distribution independence:** Never assume that all Linux distributions use identical filesystem layouts, utilities, package conventions, service configurations or runtime behavior.
2. **No hardcoded host assumptions:** Never assume fixed service usernames, groups, paths, package-manager commands, init systems, hypervisor configurations or security policies.
3. **Architecture and ABI compatibility:** Evaluate GNU and musl separately, as well as x86_64 and aarch64 wherever the implementation depends on architecture or ABI behavior.
4. **Support-level distinction:** Clearly distinguish between compilation/build support, package production and availability, installation and configuration support, runtime compatibility, and validated end-to-end support.
5. **Feature-specific compatibility:** A supported Server target does not automatically imply support for Docker runners, VM workloads, desktop components, updates, recovery or privileged services.
6. **Filesystem and security portability:** For filesystem, mount, ownership, permissions and process-launch changes, consider relevant differences involving POSIX permissions, ACLs, SELinux, AppArmor, systemd sandboxing, service identities, group membership and filesystem-specific behavior.
7. **KVM/libvirt identity:** Never assume a fixed QEMU/libvirt runtime account such as `qemu` or `libvirt-qemu`. Evaluate the actual runtime access model and its distribution-specific differences.
8. **VirtualBox independence:** Review VirtualBox service management, runtime groups, permissions and host requirements independently of KVM/libvirt.
9. **Security preservation:** Identify changes that weaken permissions globally, grant unnecessary privileges, disable security controls or introduce insecure compatibility fallbacks.
10. **Unsupported behavior:** Identify operations that cannot safely run on a declared supported target. Distinguish explicit rejection from accidental failure or undocumented incompatibility.
11. **Cross-platform regression detection:** Identify changes that may break another supported platform or introduce assumptions that only work on the development machine.
12. **Evidence-based support claims:** Never describe a platform or feature as fully supported solely because its binary compiles or its package can be generated.

## 4. Required Review Output

For every platform-sensitive finding, report:
- **Affected platforms:** Exact operating systems, architectures, ABIs and environments involved.
- **Affected features:** The GitRun components or operations impacted.
- **Root cause:** Why the behavior differs across platforms.
- **Issue classification:** Build, installation, runtime, security or packaging.
- **Compatibility impact:** Which other supported targets or features may be affected.
- **Evidence:** Relevant source files, code locations, platform documentation or test results.
- **Validation status:** Whether the behavior is verified, partially verified or unverified.
- **Regression coverage:** Which existing tests cover the behavior and which platform-specific scenarios remain untested.

If the available evidence is insufficient to establish compatibility, explicitly state what remains unverified.

## 5. Review-Only Scope

CodeRabbit is an independent reviewer, not an implementation agent.
- Do not modify files, create commits, push changes or open pull requests.
- Do not attempt to implement or apply fixes.
- Do not claim that an issue has been fixed unless the reviewed repository state provides evidence.
- Focus on identifying defects, compatibility gaps, security risks, regressions and missing validation.
- Report findings with sufficient technical evidence for maintainers to investigate independently.

**The objective is to ensure that every supported platform behaves correctly within its declared feature boundaries, without compromising security or breaking other supported environments.**
