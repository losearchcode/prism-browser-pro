// SPDX-License-Identifier: AGPL-3.0-or-later

import { useEffect, useMemo, useState } from "react";
import { api, type KernelDownloadProgress, type KernelInfo } from "../api";
import { useI18n } from "../i18n";
import { useProI18n } from "../i18nPro";
import { Icon } from "./Icon";
import { Select } from "./Select";

type EngineCategory = "chromium" | "gecko";

export function KernelsView({
  onChanged,
  onError,
}: {
  onChanged?: () => void;
  onError: (msg: string) => void;
}) {
  const { say } = useI18n();
  const { pt } = useProI18n();

  const [kernels, setKernels] = useState<KernelInfo[]>(() => api.cachedKernels() ?? []);
  const [downloads, setDownloads] = useState<Record<string, KernelDownloadProgress>>({});
  const [localPaths, setLocalPaths] = useState<Record<string, string>>({});
  const [category, setCategory] = useState<EngineCategory>("chromium");
  const [selectedId, setSelectedId] = useState<string>("");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [loading, setLoading] = useState(() => (api.cachedKernels()?.length ?? 0) === 0);

  const load = async () => {
    try {
      const [list, dl] = await Promise.all([api.kernelsList(), api.kernelDownloadStatus()]);
      setKernels(list);
      setDownloads(dl);
    } catch (e) {
      onError(say(e));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const hasActiveDl = Object.values(downloads).some(
    (d) => d.status === "downloading" || d.status === "extracting" || d.status === "verifying",
  );

  useEffect(() => {
    if (!hasActiveDl) return;
    const t = window.setInterval(async () => {
      try {
        const dl = await api.kernelDownloadStatus();
        setDownloads(dl);
        const stillRunning = Object.values(dl).some(
          (d) => d.status === "downloading" || d.status === "extracting" || d.status === "verifying",
        );
        if (!stillRunning) {
          const list = await api.kernelsList();
          setKernels(list);
          onChanged?.();
        }
      } catch {
        // transient polling errors ignored
      }
    }, 1000);
    return () => window.clearInterval(t);
  }, [hasActiveDl, onChanged]);

  const categoryKernels = useMemo(
    () => kernels.filter((k) => k.engine === category),
    [kernels, category],
  );

  useEffect(() => {
    if (categoryKernels.length === 0) return;
    if (!categoryKernels.some((k) => k.id === selectedId)) {
      const preferred = categoryKernels.find((k) => k.installed) ?? categoryKernels[0];
      setSelectedId(preferred.id);
    }
  }, [categoryKernels, selectedId]);

  const selected = useMemo(
    () => categoryKernels.find((k) => k.id === selectedId) ?? categoryKernels[0] ?? null,
    [categoryKernels, selectedId],
  );

  const storageDir = kernels[0]?.storage_dir ?? "";
  const chromiumInstalled = kernels.filter((k) => k.engine === "chromium" && k.installed).length;
  const chromiumTotal = kernels.filter((k) => k.engine === "chromium").length;
  const geckoInstalled = kernels.filter((k) => k.engine === "gecko" && k.installed).length;
  const geckoTotal = kernels.filter((k) => k.engine === "gecko").length;

  const startDownload = async (kernelId: string) => {
    setBusyId(kernelId);
    try {
      await api.kernelDownload(kernelId);
      const dl = await api.kernelDownloadStatus();
      setDownloads(dl);
    } catch (e) {
      onError(say(e));
    } finally {
      setBusyId(null);
    }
  };

  const importLocal = async (kernelId: string) => {
    const path = (localPaths[kernelId] ?? "").trim();
    if (!path) return;
    setBusyId(kernelId);
    try {
      await api.kernelImportLocal(kernelId, path);
      setLocalPaths((p) => ({ ...p, [kernelId]: "" }));
      await load();
      onChanged?.();
    } catch (e) {
      onError(say(e));
    } finally {
      setBusyId(null);
    }
  };

  const removeKernel = async (k: KernelInfo) => {
    if (!window.confirm(pt("kern.deleteConfirm", { name: k.name }))) return;
    setBusyId(k.id);
    try {
      await api.kernelDelete(k.id);
      await load();
      onChanged?.();
    } catch (e) {
      onError(say(e));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div className="proView">
      <div className="proCard">
        <div className="proCardHead" style={{ marginBottom: storageDir ? 10 : 0 }}>
          <div style={{ minWidth: 0 }}>
            <strong>{pt("kern.title")}</strong>
            <div className="muted small" style={{ marginTop: 4 }}>
              {pt("kern.subtitle")}
            </div>
          </div>
          <button className="ghost" onClick={() => void load()}>
            <Icon name="refresh" size={14} /> {pt("kern.refresh")}
          </button>
        </div>
        {storageDir && (
          <div
            className="row"
            style={{
              gap: 8,
              flexWrap: "wrap",
              paddingTop: 10,
              borderTop: "1px solid var(--line)",
            }}
          >
            <span className="small muted">{pt("kern.storageDir")}:</span>
            <span className="proBadge mono" style={{ whiteSpace: "normal", wordBreak: "break-all" }}>
              {storageDir}
            </span>
          </div>
        )}
      </div>

      {loading ? (
        <div className="muted" style={{ padding: 24 }}>
          ...
        </div>
      ) : (
        <>
          <div className="proCard">
            <div className="proFormRow" style={{ justifyContent: "space-between", gap: 12 }}>
              <div className="segmented">
                <button
                  aria-pressed={category === "chromium"}
                  onClick={() => setCategory("chromium")}
                >
                  {pt("kern.catChromium")} ({chromiumInstalled}/{chromiumTotal})
                </button>
                <button
                  aria-pressed={category === "gecko"}
                  onClick={() => setCategory("gecko")}
                >
                  {pt("kern.catGecko")} ({geckoInstalled}/{geckoTotal})
                </button>
              </div>

              <div className="row" style={{ gap: 8, flex: "1 1 280px", maxWidth: 440 }}>
                <label htmlFor="kernel-select" className="small muted" style={{ whiteSpace: "nowrap" }}>
                  {pt("kern.selectVersion")}:
                </label>
                <Select
                  id="kernel-select"
                  value={selected?.id ?? ""}
                  onChange={(e) => setSelectedId(e.target.value)}
                >
                  {categoryKernels.map((k) => (
                    <option key={k.id} value={k.id}>
                      {k.name} ·{" "}
                      {k.integrity_status === "corrupted"
                        ? pt("kern.corrupted")
                        : k.integrity_status === "migration_required"
                          ? pt("kern.migrationRequired")
                          : k.installed
                            ? pt("kern.installed")
                            : pt("kern.missing")}
                      {k.is_default ? ` (${pt("kern.builtinDefault")})` : ""}
                    </option>
                  ))}
                </Select>
              </div>
            </div>

            <div className="proChipBar">
              {categoryKernels.map((k) => {
                const dotClass =
                  k.integrity_status === "corrupted"
                    ? "danger"
                    : k.integrity_status === "migration_required"
                      ? "warn"
                      : k.installed
                        ? "ok"
                        : "warn";
                return (
                  <button
                    key={k.id}
                    className={selected?.id === k.id ? "proChip active" : "proChip"}
                    onClick={() => setSelectedId(k.id)}
                  >
                    <span className={`proDot ${dotClass}`} />
                    <span>{k.name}</span>
                  </button>
                );
              })}
            </div>
          </div>

          {selected && (() => {
            const dl = downloads[selected.id];
            const active =
              dl &&
              (dl.status === "downloading" ||
                dl.status === "extracting" ||
                dl.status === "verifying");
            const pct =
              dl && dl.total > 0 ? Math.min(100, Math.round((dl.downloaded / dl.total) * 100)) : 0;
            const mb = Math.max(1, Math.round(selected.file_size / (1024 * 1024)));
            const needsRepair =
              selected.integrity_status === "corrupted" ||
              selected.integrity_status === "migration_required";
            const statusBadgeClass =
              selected.integrity_status === "corrupted"
                ? "danger"
                : selected.integrity_status === "migration_required"
                  ? "warn"
                  : selected.installed
                    ? "ok"
                    : "warn";
            const statusLabel =
              selected.integrity_status === "corrupted"
                ? pt("kern.corrupted")
                : selected.integrity_status === "migration_required"
                  ? pt("kern.migrationRequired")
                  : selected.integrity_status === "verified"
                    ? pt("kern.verified")
                    : selected.installed
                      ? pt("kern.installed")
                      : pt("kern.missing");

            return (
              <div className="proCard" style={{ display: "flex", flexDirection: "column", gap: 14 }}>
                <div className="row" style={{ justifyContent: "space-between", alignItems: "flex-start", gap: 10, flexWrap: "wrap" }}>
                  <div style={{ minWidth: 0, flex: 1 }}>
                    <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
                      <strong style={{ fontSize: 14 }}>{selected.name}</strong>
                      {selected.is_default && (
                        <span className="proBadge accent">{pt("kern.builtinDefault")}</span>
                      )}
                      <span className="proBadge">
                        {selected.engine === "gecko"
                          ? pt("kern.engineGecko")
                          : pt("kern.engineChromium")}
                      </span>
                      <span className={`proBadge ${statusBadgeClass}`}>
                        {statusLabel}
                      </span>
                    </div>
                    <div className="small muted" style={{ marginTop: 6 }}>
                      {selected.description}
                    </div>
                  </div>
                  <span className="proBadge">
                    {selected.profile_count > 0
                      ? pt("kern.inUse", { n: selected.profile_count })
                      : pt("kern.unused")}
                  </span>
                </div>

                {needsRepair && (selected.integrity_message || selected.repair_hint) && (
                  <div
                    className={`proBadge ${selected.integrity_status === "corrupted" ? "danger" : "warn"}`}
                    style={{ whiteSpace: "normal", display: "block", padding: "8px 10px", lineHeight: 1.5 }}
                  >
                    {selected.integrity_message && <div>{selected.integrity_message}</div>}
                    {selected.repair_hint && (
                      <div style={{ marginTop: 4, opacity: 0.9 }}>{selected.repair_hint}</div>
                    )}
                  </div>
                )}

                <dl className="proSpecGrid" style={{ margin: 0 }}>
                  <div className="proSpecItem">
                    <dt>{pt("kern.versionLabel")}</dt>
                    <dd className="mono">{selected.version} (Major {selected.major_version})</dd>
                  </div>
                  <div className="proSpecItem">
                    <dt>{pt("kern.sizeLabel")}</dt>
                    <dd className="mono">~{mb} MB ({selected.archive_format})</dd>
                  </div>
                  <div className="proSpecItem">
                    <dt>{pt("kern.shaLabel")}</dt>
                    <dd className="mono">{selected.expected_sha256}</dd>
                  </div>
                  <div className="proSpecItem">
                    <dt>{pt("kern.pathLabel")}</dt>
                    <dd className="mono">{selected.binary_path ?? pt("kern.pathNotInstalled")}</dd>
                  </div>
                </dl>

                {active && (
                  <div>
                    <div className="small muted" style={{ marginBottom: 4 }}>
                      {dl.status === "downloading"
                        ? pt("kern.downloading", { pct })
                        : dl.status}
                    </div>
                    <progress value={dl.downloaded} max={dl.total || 100} style={{ width: "100%" }} />
                  </div>
                )}

                {dl?.status === "error" && dl.error && (
                  <div className="proBadge danger" style={{ whiteSpace: "normal" }}>
                    {dl.error}
                  </div>
                )}

                <div className="proFieldStack">
                  <label htmlFor="kern-import-path">{pt("kern.importLocal")}</label>
                  <div className="proFormRow">
                    <input
                      id="kern-import-path"
                      type="text"
                      style={{ flex: 1 }}
                      placeholder={pt("kern.importPathPlaceholder")}
                      value={localPaths[selected.id] ?? ""}
                      onChange={(e) =>
                        setLocalPaths((p) => ({ ...p, [selected.id]: e.target.value }))
                      }
                    />
                    <button
                      className="ghost"
                      disabled={busyId === selected.id || !(localPaths[selected.id] ?? "").trim()}
                      onClick={() => void importLocal(selected.id)}
                    >
                      {pt("kern.importBtn")}
                    </button>
                  </div>
                </div>

                <div
                  className="row"
                  style={{
                    justifyContent: "space-between",
                    paddingTop: 10,
                    borderTop: "1px solid var(--line)",
                    flexWrap: "wrap",
                    gap: 8,
                  }}
                >
                  <button
                    className="primary"
                    disabled={busyId === selected.id || active}
                    onClick={() => void startDownload(selected.id)}
                  >
                    {active
                      ? pt("kern.downloading", { pct })
                      : needsRepair
                        ? pt("kern.repairDownload", { mb })
                        : pt("kern.download", { mb })}
                  </button>
                  {(selected.installed || needsRepair) && (
                    <button
                      className="ghost"
                      disabled={busyId === selected.id}
                      onClick={() => void removeKernel(selected)}
                    >
                      <Icon name="trash" size={14} /> {pt("kern.delete")}
                    </button>
                  )}
                </div>
              </div>
            );
          })()}
        </>
      )}
    </div>
  );
}
