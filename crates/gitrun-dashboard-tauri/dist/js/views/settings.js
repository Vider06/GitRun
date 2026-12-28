import {
  invoke,
  content,
  esc,
  heading,
  panel,
  pill,
  empty,
  errorView,
  toast,
  setFooter,
  confirmModal,
} from "../lib.js";

let gitRunUpdateInProgress = false;

async function runGitRunUpdate(lineTransition = false) {
  if (gitRunUpdateInProgress) return;
  const target = document.getElementById("policy-update-details");
  if (!target) return;
  gitRunUpdateInProgress = true;
  target.innerHTML =
    '<div class="notice"><div><strong>' +
    (lineTransition
      ? "Transitioning to the selected release line…"
      : "Installing the selected GitRun update…") +
    '</strong><pre id="gitrun-update-log" class="mono" role="log" aria-live="polite"></pre></div></div>';
  const append = (message) => {
    const log = document.getElementById("gitrun-update-log");
    if (!log) return;
    log.textContent += String(message) + "\n";
    log.scrollTop = log.scrollHeight;
  };
  let unlisten = null;
  setFooter(
    lineTransition
      ? "Release-line transition running…"
      : "GitRun update running…",
  );
  try {
    const eventApi = window.__TAURI__?.event;
    if (typeof eventApi?.listen === "function") {
      unlisten = await eventApi.listen("gitrun-setup-progress", (event) => {
        const payload = event?.payload || {};
        if (typeof payload.message === "string" && payload.message.length > 0) {
          append(
            (payload.stream === "stderr" ? "[stderr] " : "") + payload.message,
          );
        }
      });
    } else {
      append(
        "Progress streaming is unavailable; waiting for the operation result.",
      );
    }
    await invoke("update_gitrun", { lineTransition });
    append(
      lineTransition
        ? "Release-line transition completed."
        : "GitRun update completed.",
    );
    setFooter(
      lineTransition
        ? "Release-line transition completed"
        : "GitRun update completed",
    );
    toast(
      lineTransition
        ? "Release-line transition completed."
        : "GitRun update completed.",
    );
  } catch (error) {
    append("FAILED: " + error);
    setFooter("GitRun update failed");
    toast("GitRun update failed: " + error, "error");
  } finally {
    if (typeof unlisten === "function") unlisten();
    gitRunUpdateInProgress = false;
  }
}

export async function renderGeneral() {
  const generation = window.__gitrunNavigationGeneration;
  content.innerHTML =
    '<div class="loading-state"><span class="loader"></span><p>Loading runner settings and health checks…</p></div>';
  let config,
    health,
    vmConfigs,
    decisions,
    updaterSettings,
    updaterInfo,
    runnerHomeStorage;
  try {
    [
      config,
      health,
      vmConfigs,
      decisions,
      updaterSettings,
      updaterInfo,
      runnerHomeStorage,
    ] = await Promise.all([
      invoke("get_config"),
      invoke("get_dashboard_health"),
      invoke("list_vm_configs"),
      invoke("list_pending_hypervisor_decisions"),
      invoke("get_updater_settings"),
      invoke("get_updater_info", { check: false }),
      invoke("get_runner_home_storage_status"),
    ]);
  } catch (error) {
    if (generation !== window.__gitrunNavigationGeneration) return;
    content.innerHTML =
      heading(
        "OPERATIONS",
        "General settings",
        "Global runner behavior, version and diagnostics.",
      ) + errorView(error);
    return;
  }
  if (generation !== window.__gitrunNavigationGeneration) return;
  content.innerHTML =
    heading(
      "OPERATIONS",
      "General settings",
      "Global runner configuration, diagnostics and update checks.",
      '<button class="btn" id="run-health-check">Run health check</button><button class="btn btn-primary" id="check-updates">Check GitRun updates</button><button class="btn" id="check-runner-updates">Check runner image</button>',
    ) +
    '<div class="grid metrics-grid"><article class="panel metric-card"><div class="metric-top">Installed version</div><div class="metric-value metric-value-compact">' +
    esc(health.version || "Unknown") +
    '</div><div class="metric-foot">Resolved by local backend</div></article><article class="panel metric-card"><div class="metric-top">Configuration</div><div class="metric-value">' +
    (health.config_ok ? "Valid" : "Issue") +
    '</div><div class="metric-foot">' +
    esc(health.config_path || "Path unavailable") +
    '</div></article><article class="panel metric-card"><div class="metric-top">Docker</div><div class="metric-value">' +
    (health.docker_ok ? "Reachable" : "Unavailable") +
    '</div><div class="metric-foot">Local daemon check</div></article><article class="panel metric-card"><div class="metric-top">GSR process</div><div class="metric-value">' +
    (health.gsr_process_seen ? "Seen" : "Missing") +
    '</div><div class="metric-foot">Presence check only</div></article></div>' +
    '<div id="update-result" class="section"></div>' +
    '<div id="runner-update-result" class="section"></div>' +
    '<section class="section panel panel-pad"><div class="section-heading"><div><h2>GitRun release line</h2><p class="section-description">This controls which signed GitRun releases the updater may select. It is shared by the CLI, Management TUI and desktop GUI.</p></div>' +
    pill(
      updaterSettings.policy === "security_only"
        ? "Security only"
        : updaterSettings.policy === "security_full_pre"
          ? "Security + Full + Pre"
          : "Security + Full",
      "info",
    ) +
    "</div>" +
    '<div class="form-grid"><div class="field"><label for="release-policy">Allowed release types</label><select id="release-policy">' +
    '<option value="security_only" ' +
    (updaterSettings.policy === "security_only" ? "selected" : "") +
    ">Security releases only</option>" +
    '<option value="security_full" ' +
    (updaterSettings.policy === "security_full" ? "selected" : "") +
    ">Security + Full releases</option>" +
    '<option value="security_full_pre" ' +
    (updaterSettings.policy === "security_full_pre" ? "selected" : "") +
    ">Security + Full + Pre-releases</option>" +
    '</select><small class="field-hint">Pre-releases are excluded by default. Security releases remain eligible in every policy.</small></div>' +
    '<div class="field"><label>Update lock</label><div class="kv"><small>' +
    esc(updaterInfo.lock?.status || "Unknown") +
    "</small><strong>" +
    esc(updaterInfo.lock?.detail || "Lock status unavailable") +
    "</strong></div></div>" +
    '<div class="field"><label>Installed package</label><div class="kv"><small>' +
    esc(updaterInfo.package || "Unknown") +
    "</small><strong>" +
    esc(
      (updaterInfo.architecture || "Unknown") +
        " · " +
        (updaterInfo.abi || "Unknown"),
    ) +
    "</strong></div></div></div>" +
    '<div class="toolbar"><span class="field-hint">Active policy: ' +
    esc(updaterSettings.policy || "Unknown") +
    '</span><button class="btn" id="check-policy-updates">Check allowed releases</button><button class="btn btn-primary" id="save-release-policy">Save release line</button></div>' +
    '<div id="policy-update-details" class="section"><div class="card-list">' +
    (updaterInfo.services || [])
      .map(
        (service) =>
          '<div class="list-row"><div class="list-row-main"><strong>' +
          esc(service.name) +
          "</strong><small>" +
          (service.installed ? "Installed" : "Not installed") +
          " · " +
          (service.active ? "Active" : "Inactive") +
          "</small></div>" +
          pill(
            service.active
              ? "Active"
              : service.installed
                ? "Inactive"
                : "Unavailable",
            service.active ? "good" : "warn",
          ) +
          "</div>",
      )
      .join("") +
    "</div>" +
    ((updaterInfo.recent_operations || []).length
      ? '<p class="field-hint">Last operation: ' +
        esc(updaterInfo.recent_operations[0].result) +
        " · " +
        esc(
          new Date(
            updaterInfo.recent_operations[0].timestamp * 1000,
          ).toLocaleString(),
        ) +
        "</p>"
      : '<p class="field-hint">No update operations recorded yet.</p>') +
    "</div></section>" +
    '<div class="two-col section">' +
    '<section class="panel panel-pad"><div class="section-heading"><h2>Runner pool</h2>' +
    pill("Global", "info") +
    '</div><p class="section-description">These are desired limits, not a live count of online or busy runners.</p><div class="form-grid"><div class="field"><label for="min-runners">Minimum runners</label><input id="min-runners" type="number" min="0" max="100" value="' +
    esc(config.min_runners) +
    '"></div><div class="field"><label for="max-runners">Maximum runners</label><input id="max-runners" type="number" min="1" max="500" value="' +
    esc(config.max_runners) +
    '"></div><div class="field"><label for="poll-interval">Scheduler poll interval (seconds)</label><input id="poll-interval" type="number" min="1" max="3600" value="' +
    esc(config.poll_interval) +
    '"></div><div class="field"><label for="idle-timeout">Idle timeout (seconds)</label><input id="idle-timeout" type="number" min="0" max="86400" value="' +
    esc(config.idle_timeout) +
    '"></div></div><div class="toolbar"><span class="field-hint">Changes affect scheduler behavior.</span><button class="btn btn-primary" id="save-general">Save runner settings</button></div></section>' +
    '<section class="panel panel-pad"><div class="section-heading"><h2>Update policy</h2>' +
    pill(config.auto_container_update ? "Scheduled" : "Manual", "info") +
    '</div><label class="checkbox-row"><input type="checkbox" id="auto-update" ' +
    (config.auto_container_update ? "checked" : "") +
    '><span><strong>Automatic runner container updates</strong>Allow GTUU to update eligible permanent runner containers on its configured schedule.</span></label><div class="field"><label for="update-time">Scheduled update time</label><input id="update-time" type="time" value="' +
    esc(config.container_update_time || "03:00") +
    '"></div><label class="checkbox-row"><input type="checkbox" id="auto-recovery" ' +
    (config.auto_container_recovery ? "checked" : "") +
    '><span><strong>Automatic container recovery</strong>Allow the configured recovery policy to restart eligible containers.</span></label><div class="field"><label>Runner image</label><div class="kv"><small>Configured image</small><strong class="mono">' +
    esc(config.runner_image || "Unknown") +
    "</strong></div></div></section>" +
    "</div>" +
    '<div class="section panel panel-pad"><div class="section-heading"><h2>Runner capacity and runtime</h2>' +
    pill("Global", "info") +
    '</div><p class="section-description">These settings shape new runner containers and host scheduling. They do not modify already-running containers unless a supported reconciliation/update operation applies them.</p><div class="form-grid"><div class="field"><label for="host-profile">Host sizing profile</label><select id="host-profile"><option value="small" ' +
    (config.host_profile === "small" ? "selected" : "") +
    '>Small</option><option value="standard" ' +
    (config.host_profile === "standard" ? "selected" : "") +
    '>Standard</option><option value="large" ' +
    (config.host_profile === "large" ? "selected" : "") +
    '>Large</option></select></div><div class="field"><label for="runner-labels">Runner labels (comma-separated)</label><input id="runner-labels" value="' +
    esc(config.runner_labels) +
    '"></div><div class="field"><label for="container-cpus">Container CPU limit</label><input id="container-cpus" value="' +
    esc(config.container_cpus) +
    '" placeholder="2"></div><div class="field"><label for="container-memory">Container memory limit</label><input id="container-memory" value="' +
    esc(config.container_memory) +
    '" placeholder="4g"></div><div class="field"><label for="container-pids-limit">Container process limit</label><input id="container-pids-limit" value="' +
    esc(config.container_pids_limit) +
    '" placeholder="512"></div><div class="field"><label for="runner-home-size">Runner home size</label><input id="runner-home-size" value="' +
    esc(config.runner_home_size) +
    '" placeholder="8g"></div><div class="field"><label for="runner-home-backend">Runner home storage</label><select id="runner-home-backend"><option value="tmpfs" ' +
    (config.runner_home_backend === "tmpfs" ? "selected" : "") +
    '>tmpfs (RAM, bounded)</option><option value="xfs" ' +
    (config.runner_home_backend === "xfs" ? "selected" : "") +
    '>XFS project quota</option><option value="btrfs" ' +
    (config.runner_home_backend === "btrfs" ? "selected" : "") +
    '>Btrfs subvolume quota</option></select><p class="field-hint">Disk quotas require the local Docker host storage root to use the selected filesystem with quota tools enabled; remote Docker hosts are unsupported.</p></div><div class="field"><label for="gtuu-timezone">Scheduled update timezone</label><select id="gtuu-timezone"><option value="utc" ' +
    (config.gtuu_schedule_timezone === "utc" ? "selected" : "") +
    '>UTC</option><option value="local" ' +
    (config.gtuu_schedule_timezone === "local" ? "selected" : "") +
    '>Host local time</option></select></div><div class="field"><label for="recovery-cooldown">Container recovery cooldown (seconds)</label><input id="recovery-cooldown" type="number" min="0" value="' +
    esc(config.container_recovery_cooldown) +
    '"></div></div><label class="checkbox-row"><input id="runner-ephemeral" type="checkbox" ' +
    (config.ephemeral ? "checked" : "") +
    '><span><strong>Prefer ephemeral runner containers</strong>Changes affect subsequent runner creation and reconciliation.</span></label><label class="checkbox-row"><input id="runner-disable-update" type="checkbox" ' +
    (config.runner_disable_update ? "checked" : "") +
    '><span><strong>Disable the runner self-update mechanism</strong>GitRun GTUU remains responsible for updating permanent runner images.</span></label><div class="toolbar"><span class="field-hint">Backend validation remains authoritative.</span><button class="btn btn-primary" id="save-capacity-settings">Save capacity settings</button></div></div>' +
    '<section class="section panel panel-pad"><div class="section-heading"><h2>Runner-home quota storage</h2>' +
    pill(
      runnerHomeStorage.configured_backend === "tmpfs"
        ? "Bounded tmpfs"
        : runnerHomeStorage.configured_backend === "btrfs" &&
            runnerHomeStorage.supported &&
            !runnerHomeStorage.quota_enabled
          ? "Btrfs quota ready"
          : runnerHomeStorage.supported
            ? "Quota enforcement enabled"
            : "Needs attention",
      runnerHomeStorage.supported ? "good" : "warn",
    ) +
    '</div><div class="form-grid"><div class="field"><label>Configured backend</label><div class="kv"><strong>' +
    esc(runnerHomeStorage.configured_backend || "Unknown") +
    "</strong><small>Limit: " +
    esc(runnerHomeStorage.configured_size || "Unknown") +
    '</small></div></div><div class="field"><label>Detected filesystem</label><div class="kv"><strong>' +
    esc(runnerHomeStorage.filesystem || "Unknown") +
    "</strong><small>" +
    esc(runnerHomeStorage.storage_root || "Storage root unavailable") +
    '</small></div></div><div class="field"><label>Quota tooling</label><div class="kv"><strong>XFS: ' +
    (runnerHomeStorage.xfs_quota_tool ? "available" : "missing") +
    " · Btrfs: " +
    (runnerHomeStorage.btrfs_tool ? "available" : "missing") +
    "</strong><small>Quota enforcement: " +
    (runnerHomeStorage.configured_backend === "tmpfs"
      ? "not required for tmpfs"
      : runnerHomeStorage.configured_backend === "btrfs" &&
          runnerHomeStorage.supported &&
          !runnerHomeStorage.quota_enabled
        ? "enabled automatically at first provisioning"
        : runnerHomeStorage.quota_enabled
          ? "enabled"
          : "not enabled") +
    ' · Local Docker host only</small></div></div></div><p class="field-hint">' +
    esc(runnerHomeStorage.detail || "Storage status unavailable") +
    '</p><p class="field-hint">Filesystem detection is a host capability check; enforcement is verified for each runner during provisioning.</p></section>' +
    '<div class="section panel panel-pad"><div class="section-heading"><h2>Pending hypervisor decisions</h2><span class="pill ' +
    ((decisions || []).length ? "warn" : "good") +
    '">' +
    (decisions || []).length +
    ' pending</span></div><p class="section-description">When KVM is unavailable, the scheduler can pause a VM setup and wait for an operator to choose whether to retry KVM or use VirtualBox.</p>' +
    ((decisions || []).length
      ? '<div class="card-list">' +
        decisions
          .map(
            (decision) =>
              '<div class="list-row"><div class="list-row-main"><strong>' +
              esc(decision.vm_name) +
              "</strong><small>" +
              esc(decision.error) +
              " · requested " +
              esc(
                new Date(Number(decision.requested_at) * 1000).toLocaleString(),
              ) +
              '</small></div><div class="heading-actions"><button class="btn" data-vm-choice="retry_kvm" data-vm-name="' +
              esc(decision.vm_name) +
              '">Retry KVM</button><button class="btn btn-primary" data-vm-choice="use_virtual_box" data-vm-name="' +
              esc(decision.vm_name) +
              '">Use VirtualBox</button></div></div>',
          )
          .join("") +
        "</div>"
      : empty(
          "No pending decisions",
          "The scheduler has no unresolved hypervisor prompts.",
        )) +
    "</div>" +
    '<div class="section panel panel-pad"><div class="section-heading"><h2>VM lifecycle</h2><button class="btn btn-primary" id="add-vm-config">＋ Add VM</button></div><p class="section-description">VM definitions are used by Logic Containers rules. Windows guests require a correctly configured Docker TLS endpoint.</p><div id="vm-management"></div></div>' +
    '<div class="section">' +
    panel(
      "Health check results",
      '<div id="health-results">' +
        (health.checks || [])
          .map(
            (check) =>
              '<div class="list-row"><div class="list-row-main"><strong>' +
              esc(check.name) +
              "</strong><small>" +
              esc(check.detail) +
              "</small></div>" +
              pill(
                check.ok ? "OK" : "Needs attention",
                check.ok ? "good" : "warn",
              ) +
              "</div>",
          )
          .join("") +
        "</div>",
    ) +
    "</div>";

  renderVmManagement(vmConfigs);
  content.querySelectorAll("[data-vm-choice]").forEach((button) =>
    button.addEventListener("click", async () => {
      const vmName = button.dataset.vmName;
      const choice = button.dataset.vmChoice;
      const ok = await confirmModal(
        "Confirm hypervisor choice?",
        "The scheduler will retry setup for " +
          vmName +
          " using " +
          (choice === "retry_kvm" ? "KVM" : "VirtualBox") +
          ". This only records your choice; the scheduler performs the actual operation.",
        "Confirm choice",
      );
      if (!ok) return;
      try {
        await invoke("respond_hypervisor_decision", { vmName, choice });
        toast("Hypervisor decision recorded.");
        await renderGeneral();
      } catch (error) {
        toast("Could not record decision: " + error, "error");
      }
    }),
  );
  document
    .getElementById("add-vm-config")
    .addEventListener("click", () => openVmModal(null, vmConfigs));
  document
    .getElementById("save-capacity-settings")
    .addEventListener("click", async () => {
      const cooldown = Number(
        document.getElementById("recovery-cooldown").value,
      );
      const cpus = document.getElementById("container-cpus").value.trim();
      const memory = document.getElementById("container-memory").value.trim();
      const pids = document.getElementById("container-pids-limit").value.trim();
      const homeSize = document.getElementById("runner-home-size").value.trim();
      if (
        !Number.isInteger(cooldown) ||
        cooldown < 0 ||
        !cpus ||
        !memory ||
        !pids ||
        !homeSize
      ) {
        toast(
          "Enter valid resource limits, runner home size and recovery cooldown.",
          "warning",
        );
        return;
      }
      const next = {
        ...config,
        host_profile: document.getElementById("host-profile").value,
        runner_labels: document.getElementById("runner-labels").value.trim(),
        container_cpus: cpus,
        container_memory: memory,
        container_pids_limit: pids,
        runner_home_size: homeSize,
        runner_home_backend: document.getElementById("runner-home-backend")
          .value,
        gtuu_schedule_timezone: document.getElementById("gtuu-timezone").value,
        container_recovery_cooldown: cooldown,
        ephemeral: document.getElementById("runner-ephemeral").checked,
        runner_disable_update: document.getElementById("runner-disable-update")
          .checked,
      };
      const saveButton = document.getElementById("save-capacity-settings");
      if (
        saveButton.disabled ||
        generation !== window.__gitrunNavigationGeneration
      )
        return;
      saveButton.disabled = true;
      saveButton.setAttribute("aria-busy", "true");
      try {
        await invoke("save_config", { updated: next });
        if (generation !== window.__gitrunNavigationGeneration) return;
        window.dispatchEvent(new Event("gitrun:config-saved"));
        toast("Capacity settings saved.");
      } catch (error) {
        if (generation === window.__gitrunNavigationGeneration)
          toast("Could not save capacity settings: " + error, "error");
      } finally {
        if (
          generation === window.__gitrunNavigationGeneration &&
          saveButton.isConnected
        ) {
          saveButton.disabled = false;
          saveButton.removeAttribute("aria-busy");
        }
      }
    });
  document
    .getElementById("save-general")
    .addEventListener("click", async () => {
      const min = Number(document.getElementById("min-runners").value);
      const max = Number(document.getElementById("max-runners").value);
      const poll = Number(document.getElementById("poll-interval").value);
      const idle = Number(document.getElementById("idle-timeout").value);
      if (
        !Number.isInteger(min) ||
        !Number.isInteger(max) ||
        min < 0 ||
        max < 1 ||
        min > max ||
        !Number.isInteger(poll) ||
        poll < 1 ||
        !Number.isInteger(idle) ||
        idle < 0
      ) {
        toast(
          "Check the numeric values: runner limits must be valid and minimum cannot exceed maximum.",
          "warning",
        );
        return;
      }
      const next = {
        ...config,
        min_runners: min,
        max_runners: max,
        poll_interval: poll,
        idle_timeout: idle,
        auto_container_update: document.getElementById("auto-update").checked,
        container_update_time:
          document.getElementById("update-time").value || "03:00",
        auto_container_recovery:
          document.getElementById("auto-recovery").checked,
      };
      const saveButton = document.getElementById("save-general");
      if (
        saveButton.disabled ||
        generation !== window.__gitrunNavigationGeneration
      )
        return;
      saveButton.disabled = true;
      saveButton.setAttribute("aria-busy", "true");
      try {
        await invoke("save_config", { updated: next });
        if (generation !== window.__gitrunNavigationGeneration) return;
        window.dispatchEvent(new Event("gitrun:config-saved"));
        toast("General settings saved.");
      } catch (error) {
        if (generation === window.__gitrunNavigationGeneration)
          toast("Could not save settings: " + error, "error");
      } finally {
        if (
          generation === window.__gitrunNavigationGeneration &&
          saveButton.isConnected
        ) {
          saveButton.disabled = false;
          saveButton.removeAttribute("aria-busy");
        }
      }
    });
  document
    .getElementById("run-health-check")
    .addEventListener("click", async () => {
      try {
        const report = await invoke("get_dashboard_health", {
          forceRefresh: true,
        });
        document.getElementById("health-results").innerHTML = (
          report.checks || []
        )
          .map(
            (check) =>
              '<div class="list-row"><div class="list-row-main"><strong>' +
              esc(check.name) +
              "</strong><small>" +
              esc(check.detail) +
              "</small></div>" +
              pill(
                check.ok ? "OK" : "Needs attention",
                check.ok ? "good" : "warn",
              ) +
              "</div>",
          )
          .join("");
        toast("Health check completed.");
      } catch (error) {
        toast("Health check failed: " + error, "error");
      }
    });
  document
    .getElementById("save-release-policy")
    .addEventListener("click", async () => {
      const button = document.getElementById("save-release-policy");
      const policy = document.getElementById("release-policy").value;
      if (button.disabled || generation !== window.__gitrunNavigationGeneration)
        return;
      button.disabled = true;
      button.setAttribute("aria-busy", "true");
      try {
        const changed = policy !== updaterSettings.policy;
        const saved = await invoke("save_updater_settings", { policy });
        if (generation !== window.__gitrunNavigationGeneration) return;
        toast("GitRun release line saved: " + saved.policy);
        await renderGeneral();
        if (changed) {
          const accepted = await confirmModal(
            "Would you like to instantly roll to the latest line version?",
            "GitRun will resolve the newest signed release permitted by the selected line. This may install a lower version than the currently installed pre-release, but only for this explicit transition. Release classification, signature, platform artifact and SHA-256 checks remain mandatory.",
            "Install latest line version",
          );
          if (accepted) await runGitRunUpdate(true);
          else
            toast(
              "Release line saved. GitRun will wait for a newer eligible release.",
            );
        }
      } catch (error) {
        if (generation === window.__gitrunNavigationGeneration)
          toast("Could not save release line: " + error, "error");
      } finally {
        if (button.isConnected) {
          button.disabled = false;
          button.removeAttribute("aria-busy");
        }
      }
    });
  document
    .getElementById("check-policy-updates")
    .addEventListener("click", async () => {
      const button = document.getElementById("check-policy-updates");
      const target = document.getElementById("policy-update-details");
      if (button.disabled) return;
      button.disabled = true;
      target.innerHTML =
        '<div class="notice"><div><strong>Checking the selected release line…</strong><p>Manifest signature and compatibility are checked without downloading or installing.</p></div></div>';
      try {
        const info = await invoke("get_updater_info", { check: true });
        const result = info.check || {};
        target.innerHTML =
          '<div class="notice ' +
          (result.error ? "danger" : result.available ? "warn" : "success") +
          '"><div><strong>' +
          esc(
            result.available
              ? "Update available: " + result.selected_version
              : result.checked
                ? "No eligible update"
                : "Update check failed",
          ) +
          "</strong><p>" +
          esc(result.detail || result.error || "No additional details.") +
          "</p>" +
          (result.release_type
            ? '<p class="field-hint">Release type: ' +
              esc(result.release_type) +
              " · Artifact: " +
              esc(result.artifact || "not resolved") +
              "</p>"
            : "") +
          (result.available
            ? '<button class="btn btn-primary" id="install-gitrun-update">Install this GitRun update</button>'
            : "") +
          ((info.recent_operations || []).length
            ? '<p class="field-hint">Last update operation: ' +
              esc(info.recent_operations[0].result) +
              " · " +
              esc(
                new Date(
                  info.recent_operations[0].timestamp * 1000,
                ).toLocaleString(),
              ) +
              "</p>"
            : '<p class="field-hint">No update operations recorded yet.</p>') +
          "</div></div>";
        if (result.available) {
          document
            .getElementById("install-gitrun-update")
            .addEventListener("click", async () => {
              const accepted = await confirmModal(
                "Install this GitRun update?",
                "GitRun will apply the newest signed release permitted by the saved release line. The operation runs now and streams its progress in this panel.",
                "Install update",
              );
              if (accepted) await runGitRunUpdate(false);
            });
        }
        if (!result.checked) toast("Update check did not complete.", "warning");
      } catch (error) {
        target.innerHTML =
          '<div class="notice danger"><div><strong>Update check failed</strong><p>' +
          esc(error) +
          "</p></div></div>";
      } finally {
        button.disabled = false;
      }
    });
  document
    .getElementById("check-runner-updates")
    .addEventListener("click", async () => {
      const target = document.getElementById("runner-update-result");
      const button = document.getElementById("check-runner-updates");
      button.disabled = true;
      target.innerHTML =
        '<div class="notice"><div><strong>Checking runner image…</strong><p>Read-only check of the configured permanent runner image.</p></div></div>';
      try {
        const result = await invoke("check_gitrun_updates");
        const available = result.runner_image_update_available === true;
        target.innerHTML =
          '<div class="notice ' +
          (available ? "warn" : result.checked ? "success" : "danger") +
          '"><div><strong>' +
          esc(
            available
              ? "Runner image update available"
              : result.checked
                ? "Runner image is current"
                : "Runner image check failed",
          ) +
          "</strong><p>" +
          esc(
            result.runner_image_status ||
              result.detail ||
              result.error ||
              "No runner image details were returned.",
          ) +
          "</p>" +
          (available
            ? '<button class="btn btn-primary" id="update-permanent-runners">Update eligible permanent runners</button><p class="field-hint">Busy permanent runners are left untouched and can be retried during a later GTUU run.</p>'
            : "") +
          "</div></div>";
        if (available) {
          document
            .getElementById("update-permanent-runners")
            .addEventListener("click", async () => {
              const accepted = await confirmModal(
                "Update the permanent runner image?",
                "GitRun will fetch and verify the signed release manifest, download the matching runner image digest, update the configured image, and reconcile eligible permanent containers. Busy runners are not stopped. GitRun itself is not updated by this operation.",
                "Update eligible runners",
                true,
              );
              if (!accepted) return;
              const action = document.getElementById(
                "update-permanent-runners",
              );
              action.disabled = true;
              try {
                await invoke("update_permanent_runners");
                toast("Runner update/reconciliation completed.");
              } catch (error) {
                toast("Runner update failed: " + error, "error");
              } finally {
                if (action.isConnected) action.disabled = false;
              }
            });
        }
        if (!result.checked)
          toast("Runner image check did not complete.", "warning");
      } catch (error) {
        target.innerHTML =
          '<div class="notice danger"><div><strong>Runner image check failed</strong><p>' +
          esc(error) +
          "</p></div></div>";
      } finally {
        button.disabled = false;
      }
    });
  document.getElementById("check-updates").addEventListener("click", () => {
    document.getElementById("check-policy-updates")?.click();
  });
  setFooter("Settings loaded · " + new Date().toLocaleTimeString());
}

function renderVmManagement(vmConfigs) {
  const target = document.getElementById("vm-management");
  if (!target) return;
  const configs = Array.isArray(vmConfigs) ? vmConfigs : [];
  target.innerHTML = configs.length
    ? '<div class="card-list">' +
      configs
        .map(
          (vm, index) =>
            '<article class="list-row"><div class="list-row-main"><strong>' +
            esc(vm.name) +
            "</strong>" +
            "<small>" +
            esc(vm.hypervisor) +
            " · " +
            (vm.is_windows ? "Windows guest" : "Linux/other guest") +
            " · " +
            esc(vm.cpus) +
            " CPU · " +
            esc(vm.memory_mb) +
            " MiB · Docker TCP " +
            esc(vm.docker_port) +
            (vm.docker_tls_cert_dir
              ? " · TLS configured"
              : " · TLS not configured") +
            "</small>" +
            '<small class="mono">' +
            esc(vm.base_disk_image) +
            "</small></div>" +
            '<div class="heading-actions"><button class="btn" data-edit-vm="' +
            index +
            '">Edit</button>' +
            '<button class="btn btn-danger" data-delete-vm="' +
            esc(vm.name) +
            '">Delete</button></div></article>',
        )
        .join("") +
      "</div>"
    : empty(
        "No VM definitions",
        "Add a VM definition to use it as a Logic Containers backend.",
      );

  target.querySelectorAll("[data-edit-vm]").forEach((button) => {
    button.addEventListener("click", () =>
      openVmModal(configs[Number(button.dataset.editVm)]),
    );
  });
  target.querySelectorAll("[data-delete-vm]").forEach((button) => {
    button.addEventListener("click", async () => {
      const name = button.dataset.deleteVm;
      const accepted = await confirmModal(
        "Delete VM definition?",
        "This removes the saved definition for " +
          name +
          ". It does not delete or stop the actual virtual machine.",
        "Delete definition",
        true,
      );
      if (!accepted) return;
      button.disabled = true;
      try {
        await invoke("delete_vm_config", { name });
        toast("VM definition deleted.");
        await renderGeneral();
      } catch (error) {
        button.disabled = false;
        toast("Could not delete VM definition: " + error, "error");
      }
    });
  });
}

function openVmModal(config = null) {
  const editing = Boolean(config);
  const hypervisor = config?.hypervisor || "Kvm";
  const activation = config?.activation || "Standard";
  const modal = document.createElement("div");
  modal.className = "modal-backdrop";
  const option = (value, label, current) =>
    '<option value="' +
    esc(value) +
    '"' +
    (value === current ? " selected" : "") +
    ">" +
    esc(label) +
    "</option>";
  modal.innerHTML =
    '<section class="modal" role="dialog" aria-modal="true" aria-labelledby="vm-modal-title">' +
    '<h2 id="vm-modal-title">' +
    (editing ? "Edit VM definition" : "Add VM definition") +
    "</h2>" +
    "<p>GitRun stores the definition; it does not install the hypervisor or create the VM here. The base image must already exist.</p>" +
    '<div class="field"><label for="vm-name">VM name</label><input id="vm-name" autocomplete="off" value="' +
    esc(config?.name || "") +
    '"' +
    (editing ? " readonly" : "") +
    "></div>" +
    '<div class="form-grid">' +
    '<div class="field"><label for="vm-hypervisor">Hypervisor</label><select id="vm-hypervisor">' +
    option("Kvm", "KVM / libvirt", hypervisor) +
    option("VirtualBox", "VirtualBox", hypervisor) +
    "</select></div>" +
    '<div class="field"><label for="vm-activation">Activation mode</label><select id="vm-activation">' +
    (activation === "EphemeralSnapshotRollback"
      ? '<option value="EphemeralSnapshotRollback" selected disabled>Unsupported · snapshot rollback is not implemented</option>'
      : "") +
    (activation === "EphemeralVm"
      ? '<option value="EphemeralVm" selected disabled>Unsupported · VM recreation is not implemented</option>'
      : "") +
    option("Standard", "Standard · start on demand", activation) +
    option("AlwaysOnExperimental", "Always on (experimental)", activation) +
    "</select></div>" +
    '<div class="field"><label for="vm-memory">Memory (MiB)</label><input id="vm-memory" type="number" min="1" max="1048576" value="' +
    esc(config?.memory_mb ?? 4096) +
    '"></div>' +
    '<div class="field"><label for="vm-cpus">vCPUs</label><input id="vm-cpus" type="number" min="1" max="256" value="' +
    esc(config?.cpus ?? 2) +
    '"></div>' +
    '<div class="field"><label for="vm-port">Docker port</label><input id="vm-port" type="number" min="1" max="65535" value="' +
    esc(config?.docker_port ?? 2376) +
    '"></div>' +
    "</div>" +
    '<div class="field"><label for="vm-base-image">Base disk image path</label><input id="vm-base-image" autocomplete="off" value="' +
    esc(config?.base_disk_image || "") +
    '" placeholder="/var/lib/libvirt/images/windows-base.qcow2"></div>' +
    '<div class="field"><label for="vm-tls-dir">Docker TLS certificate directory</label><input id="vm-tls-dir" autocomplete="off" value="' +
    esc(config?.docker_tls_cert_dir || "") +
    '" placeholder="/etc/gitrun/vm-certs/my-vm"><small class="field-hint">Every VM requires ca.pem, cert.pem and key.pem in this directory for authenticated Docker TLS. Keep key.pem private (mode 0600 or stricter).</small></div>' +
    '<label class="checkbox-row"><input id="vm-windows" type="checkbox"' +
    (config?.is_windows ? " checked" : "") +
    "><span><strong>Windows guest</strong>Apply Windows-specific runner isolation. Mutual TLS is required for every VM endpoint.</span></label>" +
    '<div class="modal-actions"><button class="btn" data-cancel>Cancel</button><button class="btn btn-primary" data-save-vm>Save definition</button></div>' +
    "</section>";
  document.body.appendChild(modal);
  const close = () => modal.remove();
  modal.querySelector("[data-cancel]").addEventListener("click", close);
  modal.addEventListener("click", (event) => {
    if (event.target === modal) close();
  });
  modal.querySelector("#vm-windows").addEventListener("change", (event) => {
    const tls = modal.querySelector("#vm-tls-dir");
    if (event.target.checked) tls.required = true;
    else tls.required = false;
  });
  modal.querySelector("[data-save-vm]").addEventListener("click", async () => {
    const name = modal.querySelector("#vm-name").value.trim();
    const baseDiskImage = modal.querySelector("#vm-base-image").value.trim();
    const memoryMb = Number(modal.querySelector("#vm-memory").value);
    const cpus = Number(modal.querySelector("#vm-cpus").value);
    const dockerPort = Number(modal.querySelector("#vm-port").value);
    const dockerTlsCertDir = modal.querySelector("#vm-tls-dir").value.trim();
    const isWindows = modal.querySelector("#vm-windows").checked;
    if (
      !name ||
      !baseDiskImage ||
      !Number.isInteger(memoryMb) ||
      memoryMb < 1 ||
      !Number.isInteger(cpus) ||
      cpus < 1 ||
      !Number.isInteger(dockerPort) ||
      dockerPort < 1 ||
      dockerPort > 65535 ||
      (isWindows && !dockerTlsCertDir)
    ) {
      toast(
        "Complete the VM name, base image and valid resource/port values. Windows guests also require a TLS certificate directory.",
        "warning",
      );
      return;
    }
    const button = modal.querySelector("[data-save-vm]");
    button.disabled = true;
    const configEntry = {
      name,
      hypervisor: modal.querySelector("#vm-hypervisor").value,
      base_disk_image: baseDiskImage,
      memory_mb: memoryMb,
      cpus,
      docker_port: dockerPort,
      docker_tls_cert_dir: dockerTlsCertDir,
      activation: modal.querySelector("#vm-activation").value,
      is_windows: isWindows,
    };
    try {
      await invoke("save_vm_config", { configEntry });
      close();
      toast("VM definition saved.");
      await renderGeneral();
    } catch (error) {
      button.disabled = false;
      toast("Could not save VM definition: " + error, "error");
    }
  });
  modal.querySelector("#vm-name").focus();
}
