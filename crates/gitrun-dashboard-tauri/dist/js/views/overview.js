import {
  invoke,
  content,
  esc,
  heading,
  metric,
  panel,
  pill,
  empty,
  errorView,
  toast,
  setFooter,
} from "../lib.js";

export async function renderOverview(
  navigate,
  cachedOverview = null,
  backgroundRefresh = false,
  resolvedSnapshots = null,
) {
  const generation = window.__gitrunNavigationGeneration;
  if (!backgroundRefresh) {
    content.innerHTML =
      '<div class="loading-state"><span class="loader"></span><p>Reading the local control plane…</p></div>';
  }
  let data, runnerSnapshot, activitySnapshot, resourceSnapshot;
  const forceRefresh = Boolean(window.__gitrunForceRefresh);
  try {
    data = cachedOverview || (await invoke("get_overview"));
  } catch (error) {
    if (generation !== window.__gitrunNavigationGeneration) return;
    content.innerHTML = errorView(error);
    return;
  }
  if (generation !== window.__gitrunNavigationGeneration) return;

  const snapshotPromise = resolvedSnapshots
    ? Promise.resolve(resolvedSnapshots)
    : Promise.all([
        invoke("get_runner_snapshot", { forceRefresh }).catch((error) => ({
          checked_at: 0,
          stale: true,
          complete: false,
          repositories_checked: 0,
          repositories_total: 0,
          workflow_repositories_checked: 0,
          workflow_runs: [],
          active_workflows: [],
          runners: [],
          warnings: [String(error)],
        })),
        invoke("get_repository_activity", { forceRefresh }).catch((error) => ({
          checked_at: 0,
          stale: true,
          complete: false,
          repositories_checked: 0,
          repositories_total: 0,
          repositories: [],
          warnings: [String(error)],
        })),
        invoke("get_host_resource_snapshot", { forceRefresh }).catch(
          (error) => ({ sampled_at: 0, stale: true, error: String(error) }),
        ),
      ]);
  let snapshots = resolvedSnapshots;
  if (!snapshots) {
    // Avoid blocking the first paint on slow GitHub requests; retain the
    // original promise so its result can be rendered without fetching again.
    let timeoutId;
    const timeoutPromise = new Promise((resolve) => {
      timeoutId = window.setTimeout(() => resolve(null), 1200);
    });
    snapshots = await Promise.race([snapshotPromise, timeoutPromise]);
    clearTimeout(timeoutId);
  }
  if (generation !== window.__gitrunNavigationGeneration) return;
  if (snapshots) {
    [runnerSnapshot, activitySnapshot, resourceSnapshot] = snapshots;
  } else {
    // Render useful local/configuration data quickly; telemetry can arrive
    // later without blocking the whole view on a slow GitHub endpoint.
    runnerSnapshot = {
      checked_at: 0,
      stale: true,
      complete: false,
      repositories_checked: 0,
      repositories_total: 0,
      workflow_repositories_checked: 0,
      workflow_runs: [],
      active_workflows: [],
      runners: [],
      warnings: [],
    };
    activitySnapshot = {
      checked_at: 0,
      stale: true,
      complete: false,
      repositories_checked: 0,
      repositories_total: 0,
      repositories: [],
      warnings: [],
    };
    resourceSnapshot = {
      sampled_at: 0,
      stale: true,
      error: "Resource sample is still loading.",
    };
    snapshotPromise
      .then((resolved) => {
        if (generation === window.__gitrunNavigationGeneration) {
          void renderOverview(navigate, data, true, resolved);
        }
      })
      .catch(() => {});
  }
  if (data.error) {
    content.innerHTML = errorView(data.error);
    return;
  }
  window.dispatchEvent(
    new CustomEvent("gitrun:mascot-state", {
      detail:
        data.recent_critical_events == null || !data.gsr_watching
          ? "serious"
          : Number(data.recent_critical_events) > 0
            ? "alert"
            : "calm",
    }),
  );
  const repos = Array.isArray(data.repositories) ? data.repositories : [];
  const activity = Array.isArray(activitySnapshot.repositories)
    ? activitySnapshot.repositories
    : [];
  const activityKnown =
    activitySnapshot.repositories_checked === repos.length &&
    repos.length === activitySnapshot.repositories_total;
  const activityByRepo = new Map(
    activity.map((item) => [item.repository, item]),
  );
  const totalStars = activity.reduce(
    (sum, item) => sum + Number(item.stars || 0),
    0,
  );
  const totalOpenPrs = activity.reduce(
    (sum, item) => sum + Number(item.open_pull_requests || 0),
    0,
  );
  const totalMergedPrs = activity.reduce(
    (sum, item) => sum + Number(item.merged_pull_requests || 0),
    0,
  );
  const runners = Array.isArray(runnerSnapshot.runners)
    ? runnerSnapshot.runners
    : [];
  const runnerCountsKnown =
    repos.length === 0 ||
    (runnerSnapshot.repositories_total === repos.length &&
      runnerSnapshot.repositories_checked ===
        runnerSnapshot.repositories_total);
  const workflowRuns = Array.isArray(runnerSnapshot.workflow_runs)
    ? runnerSnapshot.workflow_runs
    : [];
  const activeWorkflows = Array.isArray(runnerSnapshot.active_workflows)
    ? runnerSnapshot.active_workflows
    : [];
  const workflowCountsKnown =
    runnerSnapshot.workflow_repositories_checked === repos.length;
  const workflowQueued = workflowRuns.reduce(
    (sum, item) => sum + Number(item.queued || 0),
    0,
  );
  const workflowActive = workflowRuns.reduce(
    (sum, item) => sum + Number(item.in_progress || 0),
    0,
  );
  const workflowSucceeded = workflowRuns.reduce(
    (sum, item) => sum + Number(item.succeeded || 0),
    0,
  );
  const workflowFailed = workflowRuns.reduce(
    (sum, item) => sum + Number(item.failed || 0),
    0,
  );
  const onlineRunners = runners.filter((runner) => runner.online).length;
  const busyRunners = runners.filter((runner) => runner.busy).length;
  const runnerFreshness = runnerSnapshot.checked_at
    ? new Date(Number(runnerSnapshot.checked_at) * 1000).toLocaleTimeString()
    : "Not checked";
  const overviewWarnings =
    Array.isArray(data.warnings) && data.warnings.length
      ? '<div class="notice warn section"><div><strong>Overview warnings</strong>' +
        data.warnings.map((warning) => "<p>" + esc(warning) + "</p>").join("") +
        "</div></div>"
      : "";
  const resourceBar = (label, value) => {
    const known =
      value !== null &&
      value !== undefined &&
      value !== "" &&
      resourceSnapshot &&
      Number.isFinite(Number(value));
    const number = known ? Math.max(0, Math.min(100, Number(value))) : 0;
    return (
      '<div class="resource-row"><div class="resource-label"><span>' +
      esc(label) +
      "</span><strong>" +
      (known ? number.toFixed(1) + "%" : "Unknown") +
      '</strong></div><div class="resource-track"><svg viewBox="0 0 100 7" preserveAspectRatio="none" aria-hidden="true"><rect class="resource-track-bg" width="100" height="7"></rect><rect class="resource-track-fill" width="' +
      (known ? number : 0) +
      '" height="7"></rect></svg></div></div>'
    );
  };
  const renderCpuHistory = (points) => {
    const valid = (Array.isArray(points) ? points : [])
      .filter(
        (point) =>
          point &&
          Number.isFinite(Number(point.cpu_percent)) &&
          Number.isFinite(Number(point.sampled_at)),
      )
      .slice(-60);
    if (valid.length < 2)
      return '<div class="cpu-history-empty">Collecting CPU samples · the trend appears after another sample.</div>';
    const width = 600,
      height = 120,
      pad = 8;
    const coords = valid.map((point, index) => {
      const x =
        pad + (index / Math.max(1, valid.length - 1)) * (width - pad * 2);
      const y =
        height -
        pad -
        (Math.max(0, Math.min(100, Number(point.cpu_percent))) / 100) *
          (height - pad * 2);
      return x.toFixed(1) + "," + y.toFixed(1);
    });
    const area =
      pad +
      "," +
      (height - pad) +
      " " +
      coords.join(" ") +
      " " +
      (width - pad) +
      "," +
      (height - pad);
    const first = valid[0],
      last = valid[valid.length - 1];
    return (
      '<div class="cpu-history-wrap"><svg class="cpu-history" viewBox="0 0 ' +
      width +
      " " +
      height +
      '" role="img" aria-label="CPU utilization history">' +
      '<line x1="8" y1="8" x2="592" y2="8" class="cpu-gridline"/><line x1="8" y1="60" x2="592" y2="60" class="cpu-gridline"/><line x1="8" y1="112" x2="592" y2="112" class="cpu-gridline"/>' +
      '<polygon points="' +
      area +
      '" class="cpu-history-area"/><polyline points="' +
      coords.join(" ") +
      '" class="cpu-history-line"/>' +
      '</svg><div class="cpu-history-labels"><span>' +
      esc(new Date(Number(first.sampled_at) * 1000).toLocaleTimeString()) +
      "</span><span>" +
      valid.length +
      " samples · latest " +
      esc(Number(last.cpu_percent).toFixed(1)) +
      "%</span><span>" +
      esc(new Date(Number(last.sampled_at) * 1000).toLocaleTimeString()) +
      "</span></div></div>"
    );
  };
  const resourcePanel =
    '<div class="section panel panel-pad"><div class="section-heading"><h2>Host resource pressure</h2>' +
    pill(
      resourceSnapshot && !resourceSnapshot.stale
        ? "Live sample"
        : "Unknown / stale",
      resourceSnapshot && !resourceSnapshot.stale ? "good" : "warn",
    ) +
    '</div><div class="resource-grid">' +
    resourceBar("CPU", resourceSnapshot && resourceSnapshot.cpu_percent) +
    resourceBar("Memory", resourceSnapshot && resourceSnapshot.memory_percent) +
    resourceBar(
      "Critical filesystem",
      resourceSnapshot && resourceSnapshot.disk_percent,
    ) +
    '</div><div class="cpu-history-panel"><div class="section-heading"><h3>CPU utilization history</h3><span class="muted">Host-wide · last 15 minutes</span></div><div id="cpu-history-graph">' +
    renderCpuHistory(resourceSnapshot && resourceSnapshot.cpu_history) +
    '</div></div><p class="field-hint mt-12">Host-wide snapshot only; this is not per-job resource usage. ' +
    esc(
      resourceSnapshot && resourceSnapshot.sampled_at
        ? "Sampled at " +
            new Date(
              Number(resourceSnapshot.sampled_at) * 1000,
            ).toLocaleTimeString()
        : "No successful resource sample yet.",
    ) +
    (resourceSnapshot && resourceSnapshot.error
      ? " · " + esc(resourceSnapshot.error)
      : "") +
    "</p></div>";
  const runnerRows = runners
    .map(
      (runner) =>
        "<tr><td>" +
        esc(runner.repository) +
        "</td><td><strong>" +
        esc(runner.name) +
        '</strong><div class="subtle mono">ID ' +
        esc(runner.id) +
        "</div></td><td>" +
        pill(
          runner.online ? "Online" : runner.status,
          runner.online ? "good" : "bad",
        ) +
        "</td><td>" +
        pill(runner.busy ? "Busy" : "Idle", runner.busy ? "warn" : "neutral") +
        "</td><td>" +
        pill(
          runner.kind,
          runner.kind === "Permanent"
            ? "info"
            : runner.kind === "Dynamic"
              ? "good"
              : "warn",
        ) +
        "</td><td>" +
        esc(runner.container_status || "Unknown") +
        "</td></tr>",
    )
    .join("");
  const cards = repos
    .map((repo) => {
      const stats = activityByRepo.get(repo) || {};
      const stars = stats.stars == null ? "Unknown" : stats.stars;
      const openPrs =
        stats.open_pull_requests == null ? "Unknown" : stats.open_pull_requests;
      const mergedPrs =
        stats.merged_pull_requests == null
          ? "Unknown"
          : stats.merged_pull_requests;
      return `<article class="panel repo-card"><div class="repo-card-top"><div class="repo-avatar">${esc(repo.slice(0, 1).toUpperCase())}</div><div class="repo-title"><strong>${esc(repo)}</strong><small>Configured repository · operational snapshot</small></div>${pill("Configured", "good")}</div><div class="repo-card-foot"><span class="pill neutral">★ ${esc(stars)}</span><span class="pill neutral">Open PRs ${esc(openPrs)}</span><span class="pill neutral">Merged ${esc(mergedPrs)}</span><span class="pill neutral">Runner pool ${esc(data.min_runners)}–${esc(data.max_runners)}</span><button class="btn" data-open-repo="${esc(repo)}">Open repository →</button></div></article>`;
    })
    .join("");
  content.innerHTML =
    heading(
      "CONTROL PLANE",
      "Overview",
      "A clear view of what GitRun knows right now. Unknown runtime metrics stay unknown instead of being presented as zero.",
      '<button class="btn" data-action="refresh-view">↻ Refresh</button>',
    ) +
    overviewWarnings +
    '<div class="grid metrics-grid">' +
    metric("Repositories", repos.length, "Configured in GitRun", "⌘") +
    metric(
      "Runner pool target",
      String(data.min_runners) + "–" + String(data.max_runners),
      "Configured limits, not live capacity",
      "⇄",
    ) +
    metric(
      "GitVault",
      data.vault_enabled ? "Configured" : "Not configured",
      "Directory/configuration signal only",
      "▣",
    ) +
    metric(
      "Critical events",
      data.recent_critical_events == null
        ? "Unknown"
        : data.recent_critical_events,
      data.recent_critical_events == null
        ? "Event queue unavailable"
        : "Recorded in the last 24 hours",
      "!",
    ) +
    metric(
      "Online runners",
      runnerCountsKnown ? onlineRunners : "Unknown",
      runnerSnapshot.stale
        ? "Cached snapshot · " + runnerFreshness
        : "GitHub snapshot · " + runnerFreshness,
      "●",
    ) +
    metric(
      "Busy runners",
      runnerCountsKnown ? busyRunners : "Unknown",
      runnerCountsKnown
        ? "Observed GitHub runner occupancy"
        : "Some repositories could not be queried",
      "↻",
    ) +
    metric(
      "Stars",
      activityKnown ? totalStars : "Unknown",
      activitySnapshot.stale
        ? "Cached / stale repository metadata"
        : "Across configured repositories",
      "★",
    ) +
    metric(
      "Open pull requests",
      activityKnown ? totalOpenPrs : "Unknown",
      activityKnown ? "GitHub Search API count" : "Partial repository snapshot",
      "↗",
    ) +
    metric(
      "Merged pull requests",
      activityKnown ? totalMergedPrs : "Unknown",
      "GitHub Search API count · may be capped",
      "✓",
    ) +
    metric(
      "Queued workflow runs",
      workflowCountsKnown ? workflowQueued : "Unknown",
      "Latest 100 workflow runs per repository",
      "◷",
    ) +
    metric(
      "In-progress runs",
      workflowCountsKnown ? workflowActive : "Unknown",
      "Workflow-run status, not individual job count",
      "↻",
    ) +
    metric(
      "Successful runs",
      workflowCountsKnown ? workflowSucceeded : "Unknown",
      "Latest 100 workflow runs per repository",
      "✓",
    ) +
    metric(
      "Failed runs",
      workflowCountsKnown ? workflowFailed : "Unknown",
      "Latest 100 workflow runs per repository",
      "!",
    ) +
    "</div>" +
    '<div class="notice warn"><div><strong>Telemetry freshness</strong>Runner state is cached for 60 seconds; repository stars and pull-request totals are cached for 5 minutes. Individual job queues, per-job duration and resource usage are still unavailable. The workflow-run metrics below count recent workflow runs, not individual jobs.</div></div>' +
    resourcePanel +
    '<div class="section"><div class="section-heading"><h2>Repositories</h2><span class="muted">' +
    repos.length +
    " configured</span></div>" +
    (cards
      ? '<div class="grid grid-auto-cards">' + cards + "</div>"
      : empty(
          "No repositories yet",
          "Run setup to connect your first repository.",
        )) +
    "</div>" +
    ((runnerSnapshot.warnings && runnerSnapshot.warnings.length) ||
    (activitySnapshot.warnings && activitySnapshot.warnings.length)
      ? '<div class="notice warn section"><div><strong>Snapshot warnings</strong>' +
        (runnerSnapshot.warnings || [])
          .concat(activitySnapshot.warnings || [])
          .map((warning) => "<p>" + esc(warning) + "</p>")
          .join("") +
        "</div></div>"
      : "") +
    '<div class="section panel panel-pad"><div class="section-heading"><h2>Observed runners</h2><span class="muted">' +
    (runnerCountsKnown
      ? runners.length + " runner(s) · complete GitHub query"
      : "Partial / unavailable snapshot") +
    "</span></div>" +
    (runnerRows
      ? '<div class="table-wrap"><table><thead><tr><th>Repository</th><th>Runner</th><th>Status</th><th>Load</th><th>Type</th><th>Container</th></tr></thead><tbody>' +
        runnerRows +
        "</tbody></table></div>"
      : runnerCountsKnown
        ? empty(
            "No registered runners found",
            "GitHub returned no registered runners for the configured repositories.",
          )
        : empty(
            "Runner inventory unavailable",
            "GitHub runner data is unknown until authentication and API access succeed.",
          )) +
    '<p class="field-hint mt-10">Snapshot time: ' +
    esc(runnerFreshness) +
    (runnerSnapshot.stale
      ? " · stale cached data"
      : " · shared 60-second cache") +
    "</p></div>" +
    '<div class="section panel panel-pad"><div class="section-heading"><h2>Recent workflow runs</h2><span class="muted">' +
    (workflowCountsKnown
      ? "Latest 100 runs per repository"
      : "Partial / unavailable") +
    "</span></div>" +
    (workflowRuns.length
      ? '<div class="table-wrap"><table><thead><tr><th>Repository</th><th>Total</th><th>Queued</th><th>In progress</th><th>Success</th><th>Failed</th><th>Cancelled</th></tr></thead><tbody>' +
        workflowRuns
          .map(
            (item) =>
              "<tr><td>" +
              esc(item.repository) +
              "</td><td>" +
              esc(item.total) +
              "</td><td>" +
              esc(item.queued) +
              "</td><td>" +
              esc(item.in_progress) +
              "</td><td>" +
              esc(item.succeeded) +
              "</td><td>" +
              pill(item.failed, Number(item.failed) > 0 ? "bad" : "good") +
              "</td><td>" +
              esc(item.cancelled) +
              "</td></tr>",
          )
          .join("") +
        "</tbody></table></div>"
      : empty(
          "Workflow run data unavailable",
          "GitHub Actions permissions or API access may be missing.",
        )) +
    '<p class="field-hint mt-10">Workflow run snapshots share the 60-second cache with runner inventory.</p></div>' +
    '<div class="section panel panel-pad"><div class="section-heading"><h2>Fast Stop</h2><span class="muted">' +
    activeWorkflows.length +
    " active run(s)</span></div>" +
    (activeWorkflows.length
      ? '<p class="field-hint">Force-cancellation uses GitHub’s workflow-run endpoint and affects every job in that run, not just one job. Use it only when you intend to stop the entire run.</p><div class="table-wrap"><table><thead><tr><th>Repository</th><th>Workflow</th><th>Run ID</th><th>Action</th></tr></thead><tbody>' +
        activeWorkflows
          .map(
            (run) =>
              "<tr><td>" +
              esc(run.repository) +
              "</td><td><strong>" +
              esc(run.name || "Unnamed workflow") +
              '</strong><div class="subtle">' +
              esc(run.status || "in_progress") +
              '</div></td><td class="mono">' +
              esc(run.id) +
              '</td><td><button class="btn" data-fast-stop-run data-run-repo="' +
              esc(run.repository) +
              '" data-run-id="' +
              esc(run.id) +
              '">Fast Stop</button></td></tr>',
          )
          .join("") +
        "</tbody></table></div>"
      : empty(
          "No active workflow runs",
          "GitHub reports no in-progress workflow runs for the configured repositories.",
        )) +
    "</div>" +
    '<div class="two-col section">' +
    panel(
      "Runner pool",
      '<div class="kv-grid"><div class="kv"><small>Minimum target</small><strong>' +
        esc(data.min_runners) +
        '</strong></div><div class="kv"><small>Maximum target</small><strong>' +
        esc(data.max_runners) +
        '</strong></div><div class="kv"><small>Observed runners</small><strong>' +
        (runnerCountsKnown ? esc(runners.length) : "Unknown") +
        '</strong></div><div class="kv"><small>Busy runners</small><strong>' +
        (runnerCountsKnown ? esc(busyRunners) : "Unknown") +
        "</strong></div></div>",
    ) +
    panel(
      "System signals",
      '<div class="activity-item"><span class="activity-mark ' +
        (data.gsr_watching ? "good" : "bad") +
        '"></span><div><strong>GSR watchdog</strong><p>' +
        (data.gsr_watching
          ? "Process detected; enforcement still requires verification."
          : "Watchdog process was not detected.") +
        '</p></div></div><div class="activity-item"><span class="activity-mark ' +
        (data.vault_enabled ? "good" : "") +
        '"></span><div><strong>GitVault</strong><p>' +
        (data.vault_enabled
          ? "A vault directory is configured; storage health is not yet confirmed."
          : "Vault directory is not configured.") +
        '</p></div></div><div class="activity-item"><span class="activity-mark ' +
        (data.recent_critical_events == null
          ? "warn"
          : Number(data.recent_critical_events) > 0
            ? "bad"
            : "good") +
        '"></span><div><strong>Security events</strong><p>' +
        (data.recent_critical_events == null
          ? "Unknown — event queue could not be read."
          : esc(data.recent_critical_events) +
            " critical event(s) recorded in the last 24 hours.") +
        "</p></div></div>",
    ) +
    "</div>";
  content
    .querySelectorAll("[data-open-repo]")
    .forEach((button) =>
      button.addEventListener("click", () =>
        navigate("repo:" + button.dataset.openRepo),
      ),
    );
  content.querySelectorAll("[data-fast-stop-run]").forEach((button) =>
    button.addEventListener("click", async () => {
      const repository = button.dataset.runRepo || "";
      const runId = Number(button.dataset.runId);
      if (!repository || !Number.isSafeInteger(runId) || runId <= 0) {
        toast(
          "Fast Stop refused: invalid repository or workflow run ID.",
          "error",
        );
        return;
      }
      if (
        !window.confirm(
          "Force-cancel workflow run " +
            runId +
            " in " +
            repository +
            "? This affects every job in the workflow run, not just one job.",
        )
      )
        return;
      button.disabled = true;
      button.textContent = "Requesting…";
      try {
        const result = await invoke("fast_stop_workflow_run", {
          repository,
          runId,
        });
        toast(result, "success");
        window.__gitrunForceRefresh = true;
        await renderOverview(navigate, data, false);
      } catch (error) {
        toast("Fast Stop failed: " + error, "error");
        button.disabled = false;
        button.textContent = "Fast Stop";
      } finally {
        window.__gitrunForceRefresh = false;
      }
    }),
  );
  setFooter("Overview refreshed · " + new Date().toLocaleTimeString());
  if (window.__gitrunCpuHistoryTimer)
    window.clearInterval(window.__gitrunCpuHistoryTimer);
  window.__gitrunCpuHistoryTimer = window.setInterval(async () => {
    if (
      generation !== window.__gitrunNavigationGeneration ||
      !document.getElementById("cpu-history-graph")
    )
      return;
    try {
      const sample = await invoke("get_host_resource_snapshot", {
        forceRefresh: true,
      });
      if (generation !== window.__gitrunNavigationGeneration) return;
      const graph = document.getElementById("cpu-history-graph");
      if (graph) graph.innerHTML = renderCpuHistory(sample.cpu_history);
      const resourceGrid = document.querySelector(".resource-grid");
      const cpuValue =
        resourceGrid &&
        resourceGrid.querySelector(".resource-row .resource-label strong");
      if (cpuValue && sample.cpu_percent != null)
        cpuValue.textContent = Number(sample.cpu_percent).toFixed(1) + "%";
    } catch (_) {
      // Retain the last successful graph on a transient sampling failure.
    }
  }, 15000);
}
