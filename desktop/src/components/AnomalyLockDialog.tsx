// SPDX-License-Identifier: AGPL-3.0-or-later

import type { LaunchIntegrityCheckResult } from "../api";
import { useProI18n } from "../i18nPro";

export function AnomalyLockDialog({
  profileName,
  check,
  busy,
  onKeepLocked,
  onUnlockOnly,
  onUnlockAndLaunch,
}: {
  profileName: string;
  check: LaunchIntegrityCheckResult;
  busy: boolean;
  onKeepLocked: () => void;
  onUnlockOnly: () => void;
  onUnlockAndLaunch: () => void;
}) {
  const { pt } = useProI18n();
  const hasHigh = check.anomalies.some((a) => a.severity === "high");

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onKeepLocked()}>
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        style={{ width: "min(820px, 94vw)" }}
      >
        <div className="modalHead" style={{ flexDirection: "column", alignItems: "flex-start", gap: 4, paddingBottom: 12, borderBottom: "1px solid var(--line)" }}>
          <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
            <h2 style={{ margin: 0 }}>{pt("guard.title")}</h2>
            <span className={`proBadge ${hasHigh ? "danger" : "warn"}`}>
              {hasHigh ? pt("guard.sevCritical") : pt("guard.sevWarning")}
            </span>
          </div>
          <div className="muted small">
            {pt("guard.profile")}: <strong>{profileName}</strong> · {pt("guard.subtitle")}
          </div>
        </div>

        <div className="proModalScroll" style={{ display: "flex", flexDirection: "column", gap: 14, padding: "16px 20px", flex: 1 }}>
          {check.lock_reason && (
            <div className="notice warnBar" style={{ margin: 0 }}>
              {check.lock_reason}
            </div>
          )}

          {check.anomalies.length > 0 && (
            <div className="proTableWrap">
              <table className="grid">
                <thead>
                  <tr>
                    <th style={{ whiteSpace: "nowrap", minWidth: 170 }}>{pt("guard.colField")}</th>
                    <th style={{ minWidth: 170 }}>{pt("guard.colPrev")}</th>
                    <th style={{ minWidth: 170 }}>{pt("guard.colCurr")}</th>
                    <th style={{ whiteSpace: "nowrap", minWidth: 110 }}>{pt("guard.colReason")}</th>
                  </tr>
                </thead>
                <tbody>
                  {check.anomalies.map((a, i) => (
                    <tr key={`${a.field}-${i}`}>
                      <td style={{ whiteSpace: "nowrap", minWidth: 170 }}>
                        <div className="row" style={{ gap: 6, flexWrap: "nowrap" }}>
                          <strong>{a.label}</strong>
                          <span className={`proBadge ${a.severity === "high" ? "danger" : "warn"}`}>
                            {a.severity === "high" ? "HIGH" : "WARN"}
                          </span>
                        </div>
                      </td>
                      <td className="mono small" style={{ minWidth: 170, wordBreak: "break-all" }}>{a.expected || pt("guard.emptyField")}</td>
                      <td className="mono small" style={{ minWidth: 170, wordBreak: "break-all" }}>{a.actual || pt("guard.emptyField")}</td>
                      <td className="small muted" style={{ whiteSpace: "nowrap", minWidth: 110 }}>{a.field}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}

          <div className="proGrid2">
            <div className="proCard">
              <strong className="small">{pt("guard.baseline")}</strong>
              <div className="small muted mono" style={{ marginTop: 6, lineHeight: 1.6, wordBreak: "break-all" }}>
                <div>IP: {check.baseline?.exit_ip ?? pt("guard.emptyField")}</div>
                <div>Country: {check.baseline?.exit_country ?? pt("guard.emptyField")}</div>
                <div>Kernel: {check.baseline?.kernel_id ?? pt("guard.emptyField")}</div>
                <div>Proxy: {check.baseline?.proxy_fingerprint ?? pt("guard.emptyField")}</div>
              </div>
            </div>
            <div className="proCard">
              <strong className="small">{pt("guard.current")}</strong>
              <div className="small muted mono" style={{ marginTop: 6, lineHeight: 1.6, wordBreak: "break-all" }}>
                <div>IP: {check.current.exit_ip ?? pt("guard.emptyField")}</div>
                <div>Country: {check.current.exit_country ?? pt("guard.emptyField")}</div>
                <div>Kernel: {check.current.kernel_id ?? pt("guard.emptyField")}</div>
                <div>Proxy: {check.current.proxy_fingerprint ?? pt("guard.emptyField")}</div>
              </div>
            </div>
          </div>
        </div>

        <div className="modalFoot" style={{ flexWrap: "wrap", gap: 8 }}>
          <button className="ghost" disabled={busy} onClick={onKeepLocked}>
            {pt("guard.keepLocked")}
          </button>
          <div className="spacer" />
          <button className="ghost" disabled={busy} onClick={onUnlockOnly}>
            {pt("guard.unlockOnly")}
          </button>
          <button className="primary" disabled={busy} onClick={onUnlockAndLaunch}>
            {pt("guard.unlockAndLaunch")}
          </button>
        </div>
      </div>
    </div>
  );
}
