# VM provisioning boundaries — <!-- gitrun-version:start -->1.9.1<!-- gitrun-version:end -->

GitRun contains conditional VM lifecycle and managed-disk primitives for Linux hosts. These primitives do **not** make a VM's Docker daemon a supported runner backend. GitRun runner workloads currently require the local Linux Docker daemon.

Windows is unsupported in every role, including guest workloads. The legacy `VmConfig.is_windows` field is retained only so older VM definitions can still be parsed; setting it to `true` is rejected.

## Hypervisors

### KVM/libvirt

KVM is preferred when available. GitRun uses the host `virsh` and `qemu-img` command-line tools and checks for `/dev/kvm`.

### VirtualBox

VirtualBox is a conditional fallback when KVM is unavailable and VirtualBox is installed. GitRun uses `VBoxManage`.

GitRun does not provide guest operating-system images or silently install a hypervisor. The operator supplies the hypervisor, guest image and guest configuration. Hypervisor availability is conditional on the Linux host, installed tools, permissions and device access.

## VM definitions

Definitions are stored as a JSON array at:

```text
{GITRUN_STATE_DIR}/vm-configs.json
```

A definition includes a unique name, hypervisor, operator-supplied base disk image, guest resource limits, Docker endpoint port, activation mode and protected TLS credential directory. The dashboard and CLI management backend share validation and persistence for these definitions.

Only `Standard` and `AlwaysOnExperimental` activation modes are accepted. Snapshot rollback and per-workload VM recreation remain reserved modes and are rejected by configuration validation until their scheduler lifecycle integration is implemented.

## Runner-routing boundary

Logic Containers currently supports only `LocalLinux` runner routing.

The legacy `Backend::Vm { vm_name }` variant remains deserializable so an existing configuration can be diagnosed, but validation rejects it. The scheduler does not start a VM, inventory a remote Docker daemon or create runner containers there. Remote Linux Docker runner creation is also rejected because the mandatory GitRun API socket is not forwarded into remote guests.

Remove any legacy VM-backed Logic Containers rules before upgrading. The scheduler fails closed rather than silently routing those jobs to the local Docker host. VM definitions may remain on disk for operator-managed VM provisioning, but they do not authorize runner routing.

## Managed disk identity and migration

Managed VM disks live in private, service-owned storage beneath the service home. The root scheduler service receives `HOME=/root` from the systemd unit and the OpenRC/runit service launcher; root processes also have a safe `/root` fallback if `HOME` is absent.

Each newly managed disk receives a versioned identity record binding:

- the VM name;
- the configured base-image path;
- the canonical, resolved base-image path.

If a symlink or other path resolution change causes the same configured base-image string to resolve to a different file, the existing disk is rejected for automatic reuse. Older two-field identity records do not contain the resolved path and are rejected with an explicit manual-migration error. In both cases the guest disk is preserved; GitRun does not overwrite or automatically recreate it.

Existing VM definitions whose managed disks predate the identity record also require an explicit, reviewed migration. Back up the disk and verify the intended base image before creating a new identity record; do not copy or fabricate identity metadata without verifying the disk's origin.

The managed storage directory must be private and service-owned. Its path must be UTF-8 because libvirt's domain XML stores the managed disk path as XML text. Base-image paths passed to `qemu-img` and `VBoxManage` preserve native Unix path bytes and are not converted lossily for command execution.

## Base images, networking and TLS

GitRun does not provide guest operating-system images. The operator must supply a compatible base disk image and configure the guest for the intended, operator-managed purpose.

Every VM definition requires VM Docker endpoint credentials, held in an absolute, protected directory containing regular, non-symlink `ca.pem`, `cert.pem` and `key.pem` files. GitRun validates these credentials when a VM definition is saved or loaded, even though a healthy TLS endpoint does not make that endpoint a supported runner backend. The private key must not be group/world-accessible. A healthy TLS endpoint is not sufficient to make that endpoint a supported runner backend.

Do not expose a guest Docker daemon to an untrusted network. A VM is not automatically secure merely because it is a VM; protect the guest, base image, endpoint credentials and hypervisor control plane.

## Verification and deployment boundaries

KVM/libvirt and VirtualBox provisioning must be validated on the actual Linux host, including hypervisor permissions, disk ownership, guest lifecycle, supplied base images and recovery behavior. Unit tests for configuration or disk identity do not prove that a live hypervisor installation is operational.

See [Platform Support](PLATFORM_SUPPORT.md) for the supported Linux architecture, ABI, service-manager and runner-image boundaries.

<!-- Documentation refresh marker: 2026-12-29 -->
