// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

import { useEffect, useRef, useState } from "react";
import {
  api,
  type ClientNetworkSettings,
  type DomainList,
  type GatewayStatus,
  type KeptPersona,
  type LocalNetworkCheckResult,
  type ProxyNetworkCheckResult,
  type Shell,
  type SubscriptionNodeRow,
  type SystemIsolationStatus,
  type UpdateProgress,
  type UpdateSourceConfig,
  type UpstreamFuryCheck,
} from "../api";
import { RecoveryKey } from "./RecoveryKey";
import { SecondFactor } from "./SecondFactor";
import { languageNames, languages, useI18n, type Language } from "../i18n";
import { useProI18n } from "../i18nPro";
import { type Theme, themes, useTheme } from "../theme";
import { useWhenStyle, when, whenStyles } from "../when";
import { Select } from "./Select";
import { Switch, SwitchRow } from "./Switch";
import { DEFAULT_SERVER } from "../defaults";
import { Icon, type IconName } from "./Icon";
import { flag } from "../flag";
import { PartnerCard } from "./Partner";
import { USDT_TRC20 } from "../donate";

const TABS = ["general", "network", "team", "data", "about", "products", "partners"] as const;
export type SettingsTab = (typeof TABS)[number];
type Tab = SettingsTab;

/** Everything that is a preference rather than a property of a profile.
 *
 *  Tabbed rather than one long scroll. Four unrelated subjects stacked
 *  vertically means the answer to "where do I change the language" is "scroll
 *  and look", and the panel that grows fastest is the one nobody can navigate.
 *
 *  Deliberately short all the same. A settings screen that grows without
 *  resistance becomes the place decisions go to be avoided — each of these
 *  exists because leaving it out would force a choice on someone it does not
 *  fit. */
/** The issue form that turns a saved capture into a pull request
 *  (.github/workflows/persona-issue.yml). Drop the file in; a robot does the rest. */
const PERSONA_FORM = "https://github.com/furyteamtop/fury-antidetect-browser/issues/new?template=persona.yml";

export function Settings({
  shell,
  hasProject,
  onExport,
  onImport,
  onChanged,
  onGatewayStatus,
  onNetworkUpdated,
  onEnrol,
  onSignup,
  onClose,
  initialTab,
}: {
  shell: Shell;
  hasProject: boolean;
  onExport: () => void;
  onImport: () => void;
  onChanged: (s: Shell) => void;
  onGatewayStatus?: (st: GatewayStatus) => void;
  onNetworkUpdated?: (cfg: ClientNetworkSettings, localCheck?: LocalNetworkCheckResult | null) => void;
  /** Someone handed an invitation has no account to sign in with yet, and the
   *  code already carries the server address — so this is a way past the
   *  connect field, not through it. */
  onEnrol: () => void;
  onSignup: () => void;
  onClose: () => void;
  initialTab?: Tab;
}) {
  const [theme, setTheme] = useTheme();
  const { t, language, resolved, setLanguage } = useI18n();
  const { pt } = useProI18n();
  const [whenStyle, setWhenStyle] = useWhenStyle();
  const [tab, setTab] = useState<Tab>(initialTab ?? "general");
  // Prefilled with the server this machine used last. The first screen already
  // does this, and somebody working locally never reaches the first screen --
  // the window opens straight into the profile list, so THIS is where the way
  // back has to be. Reported exactly that way: "открываю лаунчер и он сразу
  // входит, кнопки войти в свой аккаунт нет".
  // Our server when this machine has used none, as the sign-up and invitation
  // screens already do: an empty field next to "Connect" left a tester asking
  // what to type.
  const [url, setUrl] = useState(shell.last_server ?? DEFAULT_SERVER);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" role="dialog" aria-modal="true">
        <div className="modalHead">
          <h2>{t("set.title")}</h2>
        </div>

        <div className="tabs" role="tablist">
          {TABS.map((x) => (
            <button key={x} role="tab" aria-selected={tab === x} onClick={() => setTab(x)}>
              {x === "network" ? pt("net.tabTitle") : t(`set.tab.${x}` as never)}
            </button>
          ))}
        </div>

        <div className="form settings" style={{ flex: 1, overflowY: "auto" }}>
          {tab === "general" && (
            <>
              <div className="settingsGroup">
                <h2>{t("set.appearance")}</h2>
                <p>{t("set.appearanceHint")}</p>
                <div className="segmented">
                  {themes.map((th) => (
                    <button
                      key={th}
                      aria-pressed={theme === th}
                      onClick={() => setTheme(th as Theme)}
                    >
                      {th === "system"
                        ? t("set.themeSystem")
                        : th === "dark"
                          ? t("set.themeDark")
                          : t("set.themeLight")}
                    </button>
                  ))}
                </div>
              </div>

              <div className="settingsGroup">
                <h2>{t("set.language")}</h2>
                <p>{t("set.languageHint")}</p>
                {/* A list rather than the segmented control the other settings use: fifteen
                    names do not fit in a row, and each is written in its own language so
                    somebody who cannot read the current interface can still find theirs. */}
                <select
                  aria-label={t("set.language")}
                  value={language}
                  onChange={(e) => setLanguage(e.target.value as Language)}
                >
                  {languages.map((l) => (
                    <option key={l} value={l}>
                      {l === "system" ? t("set.langSystem") : languageNames[l].name}
                    </option>
                  ))}
                </select>
              </div>

              <div className="settingsGroup">
                <h2>{t("col.lastOpened")}</h2>
                <p>{t("set.whenHint")}</p>
                {/* Each button is an example of itself, so the labels need no
                    words of their own in fifteen languages. */}
                <div className="segmented">
                  {whenStyles.map((w) => (
                    <button key={w} aria-pressed={whenStyle === w} onClick={() => setWhenStyle(w)}>
                      {when(new Date(Date.now() - 4 * 3_600_000).toISOString(), w, resolved).text}
                    </button>
                  ))}
                </div>
              </div>
            </>
          )}

          {tab === "network" && (
            <NetworkSettingsPanel
              onGatewayStatus={onGatewayStatus}
              onNetworkUpdated={onNetworkUpdated}
            />
          )}

          {tab === "team" && (
            <div className="settingsGroup">
              <h2>{t("set.teamServer")}</h2>
              {shell.mode === "local" ? (
                <>
                  <p>{t("set.notConnected")}</p>
                  <p className="hint">{t("set.notConnectedHint")}</p>
                  {/* The address goes in here rather than behind a first-run
                      wall. Connecting is a decision made once a team exists,
                      which is usually long after the app was installed. */}
                  <div className="row" style={{ maxWidth: 420 }}>
                    <input
                      value={url}
                      placeholder={t("set.serverPlaceholder")}
                      spellCheck={false}
                      onChange={(e) => setUrl(e.target.value)}
                    />
                    <button
                      className="primary"
                      disabled={busy || !url.trim()}
                      onClick={async () => {
                        setBusy(true);
                        setError(null);
                        try {
                          onChanged(await api.setServer(url));
                          onClose();
                        } catch (e) {
                          setError((e as Error).message);
                        } finally {
                          setBusy(false);
                        }
                      }}
                    >
                      {busy
                        ? t("srv.checking")
                        : shell.last_server && shell.last_email
                          ? t("set.signInAgain")
                          : t("set.connect")}
                    </button>
                  </div>
                  {shell.last_server && shell.last_email && (
                    <p className="hint">{t("srv.comeBack", { email: shell.last_email })}</p>
                  )}
                  {error && <p className="error">{error}</p>}
                  {/* Three ways in, and none of them should require leaving.
                      Signing up used to live only on the login screen, which is
                      the screen you see after you have already left local mode —
                      so making an account meant signing out of a session you did
                      not have, to reach a form that would have put you back
                      where you started. It is a settings decision, so it is in
                      settings.

                      Nothing else has to change for it to work: `signup` already
                      saves the server address and stores the session token, so
                      the account is created AND signed into in one step. */}
                  <div className="subActions">
                    <span className="lead">{t("set.orElse")}</span>
                    <button type="button" className="linky" onClick={onSignup}>
                      {t("signup.start")}
                    </button>
                    <button type="button" className="linky" onClick={onEnrol}>
                      {t("enrol.have")}
                    </button>
                  </div>
                  <SelfHosting />
                </>
              ) : (
                <>
                  <p className="mono">{shell.server_url}</p>
                  <div className="proSwitchGroup" style={{ margin: "var(--s-3) 0" }}>
                    <SwitchRow
                      compact
                      title={t("set.rememberKey")}
                      description={t("set.rememberKeyHint")}
                      checked={shell.remember_org_key}
                      onChange={async (checked) => onChanged(await api.setRememberOrgKey(checked))}
                    />
                  </div>
                  {/* Two different exits, and only the second one was here.
                      Signing out ends the session and leaves the server
                      configured, so the next screen is the password form with
                      the address already in it -- which is what somebody means
                      by "let me back to where I type my account". It lived in
                      Users and nowhere else, which is a strange place to look
                      for it and was reported as missing.

                      Disconnecting is the bigger hammer: it forgets the server
                      as well, and the label says so. */}
                  <button
                    onClick={async () => {
                      await api.logout();
                      onChanged(await api.shell());
                      onClose();
                    }}
                  >
                    {t("set.signOut")}
                  </button>
                  <p className="hint">{t("set.signOutHint")}</p>
                  <button
                    className="ghost"
                    style={{ marginTop: "var(--s-3)" }}
                    onClick={async () => {
                      onChanged(await api.disconnectServer());
                      onClose();
                    }}
                  >
                    {t("set.disconnect")}
                  </button>
                </>
              )}
            </div>
          )}
          {tab === "team" && shell.mode !== "local" && shell.signed_in && (
            <>
              <SecondFactor />
              <div className="settingsGroup">
                <RecoveryKey email={shell.last_email ?? ""} />
              </div>
            </>
          )}

          {tab === "data" && (
            <>
              {shell.mode === "local" && (
                <div className="settingsGroup">
                  <h2>{t("set.transfer")}</h2>
                  <p>{t("set.transferHint")}</p>
                  <div className="row">
                    <button
                      disabled={!hasProject}
                      onClick={() => {
                        onClose();
                        onExport();
                      }}
                    >
                      {t("nav.export")}
                    </button>
                    <button
                      onClick={() => {
                        onClose();
                        onImport();
                      }}
                    >
                      {t("nav.import")}
                    </button>
                  </div>
                </div>
              )}

              <DomainLists />

              <CaptureMachine team={shell.mode !== "local" && shell.signed_in} />

              <div className="settingsGroup">
                <h2>{t("set.thisMachine")}</h2>
                <dl className="kv">
                  <dt>{t("set.machineName")}</dt>
                  <dd>{shell.machine_name}</dd>
                  <dt>{t("set.agent")}</dt>
                  <dd>{shell.agent_ready ? t("set.agentRunning") : t("set.agentStopped")}</dd>
                </dl>
                <p className="hint">{t("set.machineHint")}</p>
              </div>
            </>
          )}

          {tab === "about" && <About shell={shell} support={initialTab === "about"} />}
          {tab === "products" && <Products />}
          {tab === "partners" && (
            <div className="settingsGroup">
              <h2>{t("set.tab.partners")}</h2>
              <p>{t("partner.intro")}</p>
              <PartnerCard />
            </div>
          )}
        </div>

        <div className="modalFoot">
          <div className="spacer" />
          <button className="primary" onClick={onClose}>
            {t("set.done")}
          </button>
        </div>
      </div>
    </div>
  );
}

/// What to run to have a server of your own.
///
/// In the application rather than in a document, because the person who needs
/// it has an application and not a repository — "see docs/13-self-hosting.md"
/// was an instruction they could not follow.
function SelfHosting() {
  const { t, say } = useI18n();
  const [open, setOpen] = useState(false);
  const [dir, setDir] = useState("~/fury-server");
  const [saved, setSaved] = useState<{ path: string; files: number } | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  // Step 2 used to say "from a clone of the repository", which somebody holding
  // an application does not have. The 410 KB the server is built from travels
  // inside this app, so the step is now "save them, then run this".
  const saveKit = async () => {
    setBusy(true);
    setErr(null);
    try {
      setSaved(await api.saveServerKit(dir));
    } catch (e) {
      setErr(say(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="guide">
      <button type="button" className="linky" onClick={() => setOpen(!open)}>
        <span aria-hidden="true" className="disclosure">{open ? "\u25be" : "\u25b8"}</span>{" "}
        {t("host.show")}
      </button>
      {open && (
        <div style={{ maxWidth: 620 }}>
          <p className="hint">{t("host.intro")}</p>
          <ol className="hint" style={{ paddingLeft: "1.2em", lineHeight: 1.7 }}>
            <li>{t("host.step1")}</li>
            <li>
              <p style={{ margin: 0 }}>{t("host.saveKitHint")}</p>
              <div className="row" style={{ maxWidth: 460, margin: "var(--s-2) 0" }}>
                <input
                  value={dir}
                  placeholder={t("host.saveKitPath")}
                  spellCheck={false}
                  onChange={(e) => setDir(e.target.value)}
                />
                <button type="button" disabled={busy || !dir.trim()} onClick={saveKit}>
                  {t("host.saveKit")}
                </button>
              </div>
              {err && <p className="error">{err}</p>}
              {saved && (
                <p style={{ margin: 0 }}>
                  {t("host.saveKitDone", { files: String(saved.files), path: saved.path })}
                </p>
              )}
              {t("host.step2")}
              <pre className="mono snippet">./deploy/push.sh root@ADDRESS ADDRESS-with-dashes.sslip.io</pre>
            </li>
            <li>
              {t("host.step3")}
              <pre className="mono snippet">fury-server invite --email you@example.com --org "My team"</pre>
            </li>
            <li>{t("host.step4")}</li>
          </ol>
          <p className="hint">{t("host.note")}</p>
        </div>
      )}
    </div>
  );
}

type Check = Awaited<ReturnType<typeof api.checkUpdate>>;

/** The donation address, with a copy button and the two warnings that keep
 *  money from being lost: the network, and checking the address against the
 *  published one (donate.ts says why). */
function Support({ focus }: { focus: boolean }) {
  const { t } = useI18n();
  const ref = useRef<HTMLDivElement>(null);
  const code = useRef<HTMLElement>(null);
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");
  useEffect(() => {
    if (focus) ref.current?.scrollIntoView({ block: "start" });
  }, [focus]);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(USDT_TRC20);
      setState("copied");
      window.setTimeout(() => setState((s) => (s === "copied" ? "idle" : s)), 2000);
    } catch {
      // A refusing clipboard leaves the address selected, so the next key
      // press copies it, and the line under it says so.
      const range = document.createRange();
      if (code.current) {
        range.selectNodeContents(code.current);
        const sel = window.getSelection();
        sel?.removeAllRanges();
        sel?.addRange(range);
      }
      setState("failed");
    }
  };
  return (
    <div className="settingsGroup" ref={ref} id="support">
      <h2>{t("support.h")}</h2>
      <p>{t("support.body")}</p>
      <div className="row" style={{ flexWrap: "wrap" }}>
        <code className="mono" ref={code} style={{ userSelect: "all", wordBreak: "break-all" }}>
          {USDT_TRC20}
        </code>
        <button onClick={() => void copy()}>
          <Icon name="copy" size={13} /> {state === "copied" ? t("support.copied") : t("support.copy")}
        </button>
      </div>
      <p className="hint">{state === "failed" ? t("support.copyFailed") : t("support.network")}</p>
      <p className="hint">{t("support.verify")}</p>
    </div>
  );
}

function About({ shell, support }: { shell: Shell; support: boolean }) {
  const { t, say } = useI18n();
  const { pt } = useProI18n();
  const [check, setCheck] = useState<Check | null>(null);
  const [upstreamCheck, setUpstreamCheck] = useState<UpstreamFuryCheck | null>(null);
  const [upstreamBusy, setUpstreamBusy] = useState(false);
  const [sourceCfg, setSourceCfg] = useState<UpdateSourceConfig | null>(null);
  const [repoInput, setRepoInput] = useState("");
  const [manifestInput, setManifestInput] = useState("");
  const [pubkeyInput, setPubkeyInput] = useState("");
  const [sourceSaving, setSourceSaving] = useState(false);
  const [sourceMsg, setSourceMsg] = useState<string | null>(null);
  const [sourceErr, setSourceErr] = useState<string | null>(null);
  const [installing, setInstalling] = useState<UpdateProgress | null>(null);
  const [installErr, setInstallErr] = useState<string | null>(null);
  const [localZipPath, setLocalZipPath] = useState("");
  const [localZipBusy, setLocalZipBusy] = useState(false);
  const [autoCheck, setAutoCheck] = useState(() => {
    try {
      return localStorage.getItem("fury.update.auto") !== "off";
    } catch {
      return true;
    }
  });
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void api
      .getUpdateSource()
      .then((cfg) => {
        setSourceCfg(cfg);
        setRepoInput(cfg.repo);
        setManifestInput(cfg.manifest_url);
        setPubkeyInput(cfg.pubkey);
      })
      .catch(() => {
        /* ignore outside desktop */
      });
  }, []);

  const runWithProgress = async (fn: () => Promise<void>) => {
    setInstallErr(null);
    setInstalling({ stage: "checking", received: 0, total: null, error: null });
    const timer = window.setInterval(() => {
      void api.updateProgress().then(setInstalling).catch(() => {});
    }, 250);
    try {
      await fn();
    } catch (e) {
      setInstallErr(say(e));
      setInstalling(null);
    } finally {
      window.clearInterval(timer);
    }
  };

  return (
    <>
      <div className="settingsGroup">
        <h2>Prism Browser Pro (Fury Engine)</h2>
        <p>{t("about.what")}</p>
        <dl className="kv">
          <dt>{t("about.version")}</dt>
          <dd className="mono">{shell.version}</dd>
          <dt>{pt("upd.upstreamBaseline")}</dt>
          <dd className="mono">
            {sourceCfg?.upstream_baseline ? `v${sourceCfg.upstream_baseline}` : "v0.7.5"}
          </dd>
          {shell.log_file && (
            <>
              <dt>{t("about.log")}</dt>
              <dd className="mono">{shell.log_file}</dd>
            </>
          )}
        </dl>
        {shell.log_file && <p className="hint">{t("about.logWhy")}</p>}

        <div className="proSection" style={{ marginTop: "var(--s-3)" }}>
          <div className="proSectionHead">
            <span className="proSectionTitle">{pt("upd.portableSection")}</span>
          </div>
          <p className="hint" style={{ marginTop: 0 }}>{pt("upd.portableDesc")}</p>

          <div className="proFieldStack" style={{ marginBottom: 8 }}>
            <label>{pt("upd.repoLabel")}</label>
            <input
              value={repoInput}
              spellCheck={false}
              placeholder={pt("upd.repoPlaceholder")}
              onChange={(e) => setRepoInput(e.target.value)}
            />
          </div>

          <div className="proFieldStack" style={{ marginBottom: 8 }}>
            <label>{pt("upd.manifestLabel")}</label>
            <input
              value={manifestInput}
              spellCheck={false}
              placeholder={pt("upd.manifestPlaceholder")}
              onChange={(e) => setManifestInput(e.target.value)}
            />
          </div>

          <div className="proFieldStack" style={{ marginBottom: 10 }}>
            <label>{pt("upd.pubkeyLabel")}</label>
            <input
              value={pubkeyInput}
              spellCheck={false}
              placeholder={pt("upd.pubkeyPlaceholder")}
              onChange={(e) => setPubkeyInput(e.target.value)}
            />
          </div>

          <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              disabled={sourceSaving}
              onClick={async () => {
                setSourceSaving(true);
                setSourceMsg(null);
                setSourceErr(null);
                try {
                  const saved = await api.setUpdateSource(repoInput, manifestInput, pubkeyInput);
                  setSourceCfg(saved);
                  setRepoInput(saved.repo);
                  setManifestInput(saved.manifest_url);
                  setPubkeyInput(saved.pubkey);
                  setSourceMsg(pt("upd.sourceSaved"));
                  window.setTimeout(() => setSourceMsg(null), 2600);
                } catch (e) {
                  setSourceErr(say(e));
                } finally {
                  setSourceSaving(false);
                }
              }}
            >
              {pt("upd.saveSource")}
            </button>
            <button
              type="button"
              className="primary"
              disabled={busy || !!installing}
              onClick={async () => {
                setBusy(true);
                try {
                  setCheck(await api.checkUpdate());
                } finally {
                  setBusy(false);
                }
              }}
            >
              {busy ? t("about.checking") : t("about.checkUpdates")}
            </button>
            {check?.status === "available" && (
              <button
                type="button"
                className="primary"
                disabled={!!installing}
                onClick={() => void runWithProgress(() => api.installUpdate())}
              >
                {pt("upd.installNow")}
              </button>
            )}
          </div>

          {sourceMsg && <p className="proBadge ok" style={{ marginTop: 8 }}>{sourceMsg}</p>}
          {sourceErr && <p className="error" style={{ marginTop: 8 }}>{sourceErr}</p>}

          {check && (
            <div style={{ marginTop: 10 }}>
              <p className={check.status === "available" ? "" : "hint"} style={{ margin: 0 }}>
                {check.status === "available" && (
                  <>
                    {t("about.available", { version: check.latest ?? "" })}{" "}
                    {check.url && (
                      <a
                        href={check.url}
                        onClick={(e) => {
                          e.preventDefault();
                          void api.openUrl(check.url!);
                        }}
                      >
                        {t("about.openRelease")}
                      </a>
                    )}
                  </>
                )}
                {check.status === "current" && t("about.upToDate")}
                {check.status === "unconfigured" && pt("upd.unconfigured")}
                {check.status === "unpublished" && t("about.noReleases")}
                {check.status === "unreachable" && (check.message ?? t("about.unreachable"))}
              </p>
              {check.notes && check.status === "available" && (
                <pre className="mono small muted" style={{ whiteSpace: "pre-wrap", marginTop: 6, maxHeight: 140, overflowY: "auto" }}>
                  {check.notes}
                </pre>
              )}
            </div>
          )}

          {installing && (
            <div style={{ marginTop: 8 }}>
              <div className="muted small">
                {installing.stage === "downloading" && installing.total
                  ? t("app.updateStage.downloading", {
                      percent: Math.min(100, Math.round((installing.received / installing.total) * 100)),
                    })
                  : t(`app.updateStage.${installing.stage === "downloading" ? "downloadingNoSize" : installing.stage}`)}
              </div>
              {installing.stage === "downloading" && installing.total && (
                <progress
                  value={installing.received}
                  max={installing.total}
                  style={{ width: "100%", marginTop: 4 }}
                />
              )}
            </div>
          )}
          {installErr && <p className="error" style={{ marginTop: 8 }}>{installErr}</p>}

          <div className="proFieldStack" style={{ marginTop: 14, paddingTop: 12, borderTop: "1px solid var(--line)" }}>
            <label>{pt("upd.localZipSection")}</label>
            <div className="proFormRow">
              <input
                value={localZipPath}
                spellCheck={false}
                placeholder={pt("upd.localZipPlaceholder")}
                style={{ flex: 1 }}
                onChange={(e) => setLocalZipPath(e.target.value)}
              />
              <button
                type="button"
                disabled={localZipBusy || !!installing || !localZipPath.trim()}
                onClick={async () => {
                  setLocalZipBusy(true);
                  try {
                    await runWithProgress(() => api.installPortableZip(localZipPath.trim()));
                  } finally {
                    setLocalZipBusy(false);
                  }
                }}
              >
                {pt("upd.localZipBtn")}
              </button>
            </div>
          </div>
        </div>

        <div className="proSection" style={{ marginTop: "var(--s-3)" }}>
          <div className="proSectionHead">
            <span className="proSectionTitle">{pt("upd.upstreamSection")}</span>
          </div>
          <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
            <button
              type="button"
              className="ghost"
              disabled={upstreamBusy}
              onClick={async () => {
                setUpstreamBusy(true);
                try {
                  setUpstreamCheck(await api.checkUpstreamFury());
                } finally {
                  setUpstreamBusy(false);
                }
              }}
            >
              {upstreamBusy ? t("about.checking") : pt("upd.upstreamCheckBtn")}
            </button>
            {upstreamCheck?.url && (
              <a
                href={upstreamCheck.url}
                onClick={(e) => {
                  e.preventDefault();
                  void api.openUrl(upstreamCheck.url!);
                }}
              >
                {pt("upd.upstreamOpen")}
              </a>
            )}
          </div>
          {upstreamCheck && (
            <p className="hint" style={{ marginTop: 8, marginBottom: 0 }}>
              {upstreamCheck.status === "unreachable"
                ? (upstreamCheck.message ?? t("about.unreachable"))
                : upstreamCheck.has_newer
                  ? pt("upd.upstreamNewer", {
                      latest: upstreamCheck.latest ?? "",
                      baseline: upstreamCheck.baseline,
                    })
                  : pt("upd.upstreamUpToDate", {
                      latest: upstreamCheck.latest ?? upstreamCheck.baseline,
                    })}
            </p>
          )}
        </div>

        <div className="proSwitchGroup" style={{ marginTop: "var(--s-3)" }}>
          <SwitchRow
            compact
            title={t("about.autoCheck")}
            description={t("about.noAutoInstall")}
            checked={autoCheck}
            onChange={(checked) => {
              setAutoCheck(checked);
              try {
                localStorage.setItem("fury.update.auto", checked ? "on" : "off");
              } catch {
                /* a private window: the choice lasts this session */
              }
            }}
          />
        </div>
      </div>

      <Support focus={support} />

      <div className="settingsGroup">
        <h2>{t("about.licence")}</h2>
        <p>{t("about.licenceBody")}</p>
        <p className="hint">{t("about.licenceWhy")}</p>
        {/* DB-IP Lite is CC BY 4.0: the attribution is a condition of using it
            (agent/src/geodb.rs). */}
        <p className="hint">
          {t("about.geoData")}{" "}
          <a
            href="https://db-ip.com"
            target="_blank"
            rel="noreferrer"
            onClick={(e) => {
              e.preventDefault();
              void api.openUrl("https://db-ip.com");
            }}
          >
            IP Geolocation by DB-IP
          </a>{" "}
          (CC BY 4.0)
        </p>
      </div>

      <div className="settingsGroup">
        <h2>{t("about.author")}</h2>
        <dl className="kv">
          <dt>{t("about.madeBy")}</dt>
          <dd>Bogdan Shapovalov</dd>
          <dt>{t("about.contact")}</dt>
          <dd>
            <a
              href="https://t.me/shapovalovbogdan"
              target="_blank"
              rel="noreferrer"
              onClick={(e) => {
                e.preventDefault();
                void api.openUrl("https://t.me/shapovalovbogdan");
              }}
            >
              @shapovalovbogdan
            </a>
          </dd>
          <dt>{t("about.source")}</dt>
          <dd>
            {/* target="_blank" alone does nothing here, and this link was proof
                of it: a Tauri window has no tab to open and no browser behind
                it, so the click was silence. Same handler as the release link
                above -- the href stays for the address on hover and for a
                right-click copy, and the click is handed to the system. */}
            <a
              href="https://github.com/furyteamtop/fury-antidetect-browser"
              target="_blank"
              rel="noreferrer"
              onClick={(e) => {
                e.preventDefault();
                void api.openUrl("https://github.com/furyteamtop/fury-antidetect-browser");
              }}
            >
              github.com/furyteamtop/fury-antidetect-browser
            </a>
          </dd>
        </dl>
      </div>
    </>
  );
}

/** The relay's domain lists: pasted text, saved under a name, chosen per
 *  profile in its editor.
 *
 *  This screen is the whole of the feature's interface, and it is dated
 *  12.09.2026 while blocklist.rs is dated 07.08.2026: the relay refused hosts
 *  for five weeks with no way for anyone to tell it which. The audit in
 *  docs/12 found the same shape three times in one day — extensions, disk
 *  usage, this — and the lesson recorded there applies: a feature the operator
 *  cannot reach is a feature the product does not have. */
function DomainLists() {
  const { t, say } = useI18n();
  const [lists, setLists] = useState<DomainList[]>([]);
  const [name, setName] = useState("");
  const [text, setText] = useState("");
  const [isNew, setIsNew] = useState(true);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const reload = async () => {
    try {
      setLists(await api.blocklists());
    } catch (e) {
      setError(say(e));
    }
  };
  useEffect(() => {
    void reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const pick = async (n: string) => {
    setNote(null);
    setError(null);
    if (n === "") {
      setIsNew(true);
      setName("");
      setText("");
      return;
    }
    setIsNew(false);
    setName(n);
    try {
      setText((await api.readBlocklist(n)).text);
    } catch (e) {
      setError(say(e));
    }
  };

  return (
    <div className="settingsGroup">
      <h2>{t("set.domainLists")}</h2>
      <p className="hint">{t("set.domainListsHint")}</p>
      <div className="field">
        <label htmlFor="dl-pick">{t("set.listName")}</label>
        <div>
          <Select id="dl-pick" value={isNew ? "" : name} onChange={(e) => void pick(e.target.value)}>
            <option value="">{t("set.listNew")}</option>
            {lists.map((l) => (
              <option key={l.name} value={l.name}>
                {l.name} — {l.local ? t("pd.listLocal", { n: l.domains }) : l.allow_only ? t("pd.listAllowOnly", { n: l.domains }) : t("pd.listBlocks", { n: l.domains })}
              </option>
            ))}
          </Select>
          {isNew && (
            <>
              <input
                style={{ marginTop: "var(--s-2)" }}
                value={name}
                placeholder="ads"
                onChange={(e) => setName(e.target.value)}
              />
              <p className="hint">{t("set.listNameHint")}</p>
            </>
          )}
        </div>
      </div>
      <div className="field">
        <label htmlFor="dl-text">{t("set.listText")}</label>
        <div>
          <textarea
            id="dl-text"
            rows={8}
            value={text}
            spellCheck={false}
            style={{ width: "100%", fontFamily: "var(--mono)", fontSize: 12 }}
            placeholder={"@allow-only\nfacebook.com\n||fbcdn.net^"}
            onChange={(e) => setText(e.target.value)}
          />
          <div style={{ display: "flex", gap: "var(--s-2)", marginTop: "var(--s-2)" }}>
            <button
              className="primary"
              disabled={busy || !name.trim() || !text.trim()}
              onClick={async () => {
                setBusy(true);
                setError(null);
                setNote(null);
                try {
                  const saved = await api.saveBlocklist(name.trim(), text);
                  setNote(
                    t("set.listSaved", {
                      n: saved.domains,
                      mode: saved.local ? t("set.listModeLocal") : saved.allow_only ? t("set.listModeAllow") : "",
                    }),
                  );
                  setIsNew(false);
                  await reload();
                } catch (e) {
                  setError(say(e));
                } finally {
                  setBusy(false);
                }
              }}
            >
              {t("set.listSave")}
            </button>
            {!isNew && (
              <button
                className="ghost danger"
                disabled={busy}
                onClick={async () => {
                  setBusy(true);
                  setError(null);
                  try {
                    await api.deleteBlocklist(name);
                    await pick("");
                    await reload();
                  } catch (e) {
                    setError(say(e));
                  } finally {
                    setBusy(false);
                  }
                }}
              >
                {t("set.listDelete")}
              </button>
            )}
          </div>
          {note && <p>{note}</p>}
          {error && <p className="error">{error}</p>}
        </div>
      </div>
    </div>
  );
}

/** This machine as a persona, for the catalogue.
 *
 *  The catalogue has 27 machines and two are measured; the rest are derived
 *  from those two. The machines that would widen the crowd belong to the
 *  people who installed the .dmg. This button runs the same capture the
 *  maintainers run — the installed Chrome at the detect-suite probe, in a
 *  throwaway profile — converts it, and shows the whole result before offering
 *  to write a file. It sends nothing: getting the file into the repository is
 *  a pull request, because README says "no telemetry" and means it.
 *
 *  The warning on screen is not boilerplate. A persona IS this machine's
 *  fingerprint — publishing it publishes how this computer looks to any site.
 *  For the laptop that runs live accounts that is a bad idea, and the screen
 *  says so before the button does anything. */
function CaptureMachine({ team }: { team: boolean }) {
  const { t, say } = useI18n();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ persona: Record<string, unknown> & { id: string }; problems: string[]; browser: string } | null>(null);
  const [saved, setSaved] = useState<string | null>(null);
  const [usedHere, setUsedHere] = useState<string | null>(null);
  const [shared, setShared] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Machines already kept here, each addable to the team. "Add to the team"
  // was only on the result of a fresh capture, and a tester whose machine was
  // already in use looked for it and found it nowhere (13.10.2026).
  const [kept, setKept] = useState<KeptPersona[]>([]);
  const [keptShared, setKeptShared] = useState<Record<string, string>>({});
  // Its own error line, under the list: the group's is under the capture
  // button, a screen away from the row that failed.
  const [keptError, setKeptError] = useState<string | null>(null);
  const reloadKept = async () => {
    try {
      setKept(await api.keptPersonas());
    } catch {
      setKept([]);
    }
  };
  useEffect(() => {
    void reloadKept();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [team]);

  return (
    <div className="settingsGroup">
      <h2>{t("cap.title")}</h2>
      <p className="hint">{t("cap.why")}</p>
      <div className="verdict bad" style={{ marginBottom: "var(--s-3)" }}>{t("cap.warning")}</div>
      <p className="hint">{t("cap.what")}</p>
      <div className="row">
        <button
          disabled={busy}
          onClick={async () => {
            setBusy(true);
            setError(null);
            setSaved(null);
            setResult(null);
            try {
              setResult(await api.capturePersona());
            } catch (e) {
              setError(say(e));
            } finally {
              setBusy(false);
            }
          }}
        >
          {busy ? t("cap.running") : t("cap.run")}
        </button>
      </div>
      {error && <p className="error">{error}</p>}
      {result && (
        <div style={{ marginTop: "var(--s-3)" }}>
          <p>
            <strong>{result.persona.id}</strong>
            <span className="muted small"> · {result.browser}</span>
          </p>
          {result.problems.length === 0 ? (
            <div className="verdict good">{t("cap.consistent")}</div>
          ) : (
            <div className="verdict bad">
              <div>{t("cap.problems")}</div>
              {result.problems.map((x) => <div key={x}>{x}</div>)}
            </div>
          )}
          <textarea
            readOnly
            rows={12}
            spellCheck={false}
            value={JSON.stringify(result.persona, null, 2)}
            style={{ width: "100%", fontFamily: "var(--mono)", fontSize: 11, marginTop: "var(--s-2)" }}
          />
          <p className="hint">{t("cap.inFile")}</p>
          {/* "Use on this computer" first and primary: it is what someone who
              asked for a snapshot of their machine wants, and it makes the
              machine appear in the list. Saving to Downloads only writes a
              file for the catalogue, and as the primary button it was the one
              pressed, after which the machine "did not appear anywhere"
              (tester, 13.10.2026). */}
          <div className="row" style={{ marginTop: "var(--s-2)" }}>
            <button
              className="primary"
              disabled={busy || result.problems.length > 0}
              onClick={async () => {
                try {
                  setUsedHere(await api.usePersonaHere(result.persona));
                  void reloadKept();
                } catch (e) {
                  setError(say(e));
                }
              }}
            >
              {t("cap.useHere")}
            </button>
            {team && (
              <button
                disabled={busy || result.problems.length > 0}
                onClick={async () => {
                  try {
                    setShared(await api.sharePersonaWithTeam(result.persona));
                    void reloadKept();
                  } catch (e) {
                    setError(say(e));
                  }
                }}
              >
                {t("cap.shareTeam")}
              </button>
            )}
            <button
              disabled={busy}
              onClick={async () => {
                try {
                  setSaved(await api.savePersonaFile(result.persona));
                } catch (e) {
                  setError(say(e));
                }
              }}
            >
              {t("cap.save")}
            </button>
          </div>
          {result.problems.length > 0 && <p className="hint">{t("cap.useHereRefused")}</p>}
          {usedHere && <p className="hint">{t(team ? "cap.usedHereTeam" : "cap.usedHere", { id: usedHere })}</p>}
          {shared && <p className="hint">{t("cap.shared", { id: shared })}</p>}
          {saved && (
            <p className="hint">
              {t("cap.saved", { path: saved })} {t("cap.next")}{" "}
              <a
                href={PERSONA_FORM}
                target="_blank"
                rel="noreferrer"
                onClick={(e) => {
                  e.preventDefault();
                  void api.openUrl(PERSONA_FORM);
                }}
              >
                {t("cap.openForm")}
              </a>
            </p>
          )}
        </div>
      )}
      {kept.length > 0 && (
        <div style={{ marginTop: "var(--s-4)" }}>
          <h3>{t("cap.keptTitle")}</h3>
          <p className="hint">{team ? t("cap.keptHintTeam") : t("cap.keptHint")}</p>
          {kept.map((k) => (
            <div key={k.id} style={{ marginTop: "var(--s-2)" }}>
              <div className="row" style={{ justifyContent: "space-between" }}>
                <span>
                  <strong>{k.id}</strong>
                  <span className="muted small"> · {describeMachine(k.persona)}</span>
                </span>
                {team &&
                  (k.in_team ? (
                    <span className="muted small" style={{ whiteSpace: "nowrap" }}>{t("cap.inTeam")}</span>
                  ) : (
                    <button
                      style={{ flexShrink: 0 }}
                      onClick={async () => {
                        setKeptError(null);
                        try {
                          const id = await api.sharePersonaWithTeam(k.persona);
                          setKeptShared((m) => ({ ...m, [k.id]: id }));
                          void reloadKept();
                        } catch (e) {
                          setKeptError(say(e));
                        }
                      }}
                    >
                      {t("cap.shareTeam")}
                    </button>
                  ))}
              </div>
              {keptShared[k.id] && <p className="hint">{t("cap.shared", { id: keptShared[k.id] })}</p>}
            </div>
          ))}
          {keptError && <p className="error">{keptError}</p>}
        </div>
      )}
    </div>
  );
}

/** "macOS 15 · Apple M2 · 1512×982", from a persona file's own fields. */
function describeMachine(p: Record<string, unknown>): string {
  const o = (v: unknown) => (v && typeof v === "object" ? (v as Record<string, unknown>) : {});
  const os = o(p.os);
  const gpu = o(p.gpu);
  const screen = o(p.screen);
  return [
    [os.name, os.name === "Windows" ? windowsRelease(String(os.version ?? "")) : os.version].filter(Boolean).join(" "),
    gpu.webgl_renderer,
    screen.width && screen.height ? `${screen.width}×${screen.height}` : null,
  ]
    .filter(Boolean)
    .join(" · ");
}

/** A capture kept before 0.3.10 stores Client Hints' platformVersion as the
 *  version, and on Windows that is not the release: Windows 10 1809 says
 *  7.0.0. Same table as shared-rs persona.rs `windows_release`. */
function windowsRelease(v: string): string {
  if (!v.includes(".")) return v;
  const [major, minor] = v.split(".").map((x) => parseInt(x, 10));
  if (major === 0) return ({ 1: "7", 2: "8", 3: "8.1" } as Record<number, string>)[minor] ?? v;
  if (major >= 1 && major <= 10) return "10";
  if (major >= 13) return "11";
  return v;
}

/** The developer's other products, the same list FuryMail's About shows.
 *
 *  Fury is free, and the people who use it are the audience for the rest:
 *  agencies running accounts, SEO people. Asked for on 14.10.2026 so that
 *  somebody using the antidetect sees what else there is. Plain links, opened
 *  in the system browser; nothing here is fetched or reported. */
const DEVELOPER_TELEGRAM = "https://t.me/mrbogdan";

const PRODUCTS: { name: string; detail: "prod.crm" | "prod.seoPlugin" | "prod.seoExtension" | "prod.mail"; icon: IconName; url: string | null }[] = [
  { name: "FuryCRM", detail: "prod.crm", icon: "people", url: "https://furycrm.ru" },
  { name: "SEO Fury", detail: "prod.seoPlugin", icon: "puzzle", url: "https://seo-fury.com" },
  {
    name: "SEO Fury — SEO Auditor",
    detail: "prod.seoExtension",
    icon: "globe",
    url: "https://chromewebstore.google.com/detail/seo-fury-%E2%80%94-seo-auditor/omkoncaffmikgcdndbnnokjggdmkfkce",
  },
  // The Mac App Store page without a storefront or a language in it, so it
  // opens in the reader's own store and language.
  { name: "FuryMail", detail: "prod.mail", icon: "mail", url: "https://apps.apple.com/app/furymail/id6814842270?mt=12" },
];

function Products() {
  const { t } = useI18n();
  const open = (url: string) => void api.openUrl(url);
  return (
    <>
      <div className="settingsGroup">
        <div className="devCard">
          <div className="devAvatar" aria-hidden="true">БШ</div>
          <div className="devWho">
            <div className="devName">Bogdan Shapovalov</div>
            <div className="muted small">{t("prod.role")}</div>
          </div>
          <button className="primary" onClick={() => open(DEVELOPER_TELEGRAM)}>
            <Icon name="send" /> {t("prod.telegram")}
          </button>
        </div>
      </div>
      <div className="settingsGroup">
        <h2>{t("set.tab.products")}</h2>
        <p>{t("prod.intro")}</p>
        <div className="productList">
          {PRODUCTS.map((p) => (
            <div key={p.name} className="productRow">
              <span className="productIcon">
                <Icon name={p.icon} size={18} />
              </span>
              <div className="productText">
                <div className="productName">{p.name}</div>
                <div className="muted small">{t(p.detail)}</div>
              </div>
              {p.url ? (
                <button className="ghost" onClick={() => open(p.url!)}>
                  {t("prod.open")} <Icon name="external" size={13} />
                </button>
              ) : (
                <span className="muted small">{t("prod.soon")}</span>
              )}
            </div>
          ))}
        </div>
      </div>
    </>
  );
}

const DEFAULT_CLIENT_NET: ClientNetworkSettings = {
  network_mode: "system",
  compat_mode: false,
  custom_proxy_kind: "http",
  custom_proxy_host: "",
  custom_proxy_port: 7890,
  custom_proxy_username: "",
  custom_proxy_password: "",
  auto_check_proxy_ip: true,
  ip_check_channel: "auto",
  ip_check_custom_url: "",
  bypass_domains: ["localhost", "127.0.0.1"],
  gateway_auto_start: true,
  strict_system_isolation: false,
};

function toExitSummary(res: ProxyNetworkCheckResult): LocalNetworkCheckResult {
  return {
    ok: res.ok,
    mode: res.mode,
    proxy_used: res.proxy_used,
    channel: res.channel,
    ip: res.ip,
    country: res.country,
    country_code: res.country_code,
    city: res.city,
    timezone: res.timezone,
    org: res.org,
    latency_ms: res.latency_ms,
    error: res.error,
  };
}

function NetworkSettingsPanel({
  onGatewayStatus,
  onNetworkUpdated,
}: {
  onGatewayStatus?: (st: GatewayStatus) => void;
  onNetworkUpdated?: (cfg: ClientNetworkSettings, localCheck?: LocalNetworkCheckResult | null) => void;
}) {
  const { say } = useI18n();
  const { pt } = useProI18n();

  const [cfg, setCfg] = useState<ClientNetworkSettings>(DEFAULT_CLIENT_NET);
  const [builtinNodes, setBuiltinNodes] = useState<SubscriptionNodeRow[]>([]);
  const [savedBuiltinNode, setSavedBuiltinNode] = useState<string | null>(null);
  const [whitelistText, setWhitelistText] = useState("localhost\n127.0.0.1");
  const [gwStatus, setGwStatus] = useState<GatewayStatus | null>(null);
  const [isoStatus, setIsoStatus] = useState<SystemIsolationStatus | null>(null);
  const [isoBusy, setIsoBusy] = useState(false);
  const [localCheck, setLocalCheck] = useState<LocalNetworkCheckResult | null>(null);
  const [proxyCheck, setProxyCheck] = useState<ProxyNetworkCheckResult | null>(null);
  const [checkingLocal, setCheckingLocal] = useState(false);
  const [checkingProxy, setCheckingProxy] = useState(false);
  const [gwBusy, setGwBusy] = useState(false);
  const [saving, setSaving] = useState(false);
  const [savedMsg, setSavedMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const refreshIsolationStatus = async () => {
    setIsoBusy(true);
    try {
      const iso = await api.systemIsolationStatus();
      setIsoStatus(iso);
    } catch {
      // Ignore if backend does not support systemIsolationStatus yet
    } finally {
      setIsoBusy(false);
    }
  };

  useEffect(() => {
    void Promise.all([
      api.clientNetworkGet(),
      api.gatewayStatus(),
      api.systemIsolationStatus().catch(() => null),
    ])
      .then(([net, gw, iso]) => {
        setCfg(net);
        setSavedBuiltinNode(net.network_mode === "builtin" ? net.builtin_node_id ?? null : null);
        setWhitelistText((net.bypass_domains ?? []).join("\n"));
        setGwStatus(gw);
        onGatewayStatus?.(gw);
        if (iso) setIsoStatus(iso);
      })
      .catch((e) => setError(say(e)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    if (cfg.network_mode !== "builtin") return;
    let cancelled = false;
    void api.subscriptionNodes(null).then((nodes) => {
      if (!cancelled) setBuiltinNodes(nodes.filter((node) => !node.is_orphaned));
    }).catch((e) => {
      if (!cancelled) setError(say(e));
    });
    return () => { cancelled = true; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cfg.network_mode]);

  const buildDraft = (override?: Partial<ClientNetworkSettings>): ClientNetworkSettings => {
    const merged = { ...cfg, ...override };
    return {
      ...merged,
      bypass_domains: whitelistText
        .split(/[\n,;]+/)
        .map((s) => s.trim())
        .filter(Boolean),
    };
  };

  const persist = async (next: ClientNetworkSettings) => {
    setSaving(true);
    setError(null);
    setSavedMsg(null);
    try {
      const saved = await api.clientNetworkSet(next);
      setCfg(saved);
      setSavedBuiltinNode(saved.network_mode === "builtin" ? saved.builtin_node_id ?? null : null);
      setWhitelistText((saved.bypass_domains ?? []).join("\n"));
      setSavedMsg(pt("net.savedToast"));
      onNetworkUpdated?.(saved);
      void refreshIsolationStatus();
      window.setTimeout(() => setSavedMsg(null), 2600);
    } catch (e) {
      setError(say(e));
    } finally {
      setSaving(false);
    }
  };

  const runCheckLocal = async () => {
    setCheckingLocal(true);
    setError(null);
    try {
      const draft = buildDraft();
      const res = await api.clientNetworkCheckLocal(draft);
      setLocalCheck(res);
      if (draft.network_mode === "direct") {
        onNetworkUpdated?.(draft, res);
      }
    } catch (e) {
      setError(say(e));
    } finally {
      setCheckingLocal(false);
    }
  };

  const runCheckProxy = async () => {
    setCheckingProxy(true);
    setError(null);
    try {
      const draft = buildDraft();
      const res = await api.clientNetworkCheckProxy(draft);
      setProxyCheck(res);
      if (draft.network_mode !== "direct") {
        onNetworkUpdated?.(draft, toExitSummary(res));
      }
    } catch (e) {
      setError(say(e));
    } finally {
      setCheckingProxy(false);
    }
  };

  const toggleGateway = async (action: "start" | "stop" | "refresh") => {
    setGwBusy(true);
    setError(null);
    try {
      const st =
        action === "start"
          ? await api.gatewayStart()
          : action === "stop"
            ? await api.gatewayStop()
            : await api.gatewayStatus();
      setGwStatus(st);
      onGatewayStatus?.(st);
    } catch (e) {
      setError(say(e));
    } finally {
      setGwBusy(false);
    }
  };

  return (
    <>
      <div style={{ marginBottom: "var(--s-3)" }}>
        <h2 style={{ margin: "0 0 4px", fontSize: 16 }}>{pt("net.headerTitle")}</h2>
        <p className="hint" style={{ margin: 0 }}>{pt("net.headerDesc")}</p>
      </div>

      <div className="proSection">
        <div className="proSectionHead">
          <span className="proSectionTitle">{pt("net.connTitle")}</span>
        </div>

        <div className="proSettingRow">
          <div className="proSettingMeta">
            <div className="proSettingLabel">{pt("net.modeLabel")}</div>
          </div>
          <div className="proSettingCtrl" style={{ width: 210 }}>
            <Select
              value={cfg.network_mode}
              onChange={(e) => {
                const mode = e.target.value as ClientNetworkSettings["network_mode"];
                setProxyCheck(null);
                setLocalCheck(null);
                setCfg((c) => ({
                  ...c,
                  network_mode: mode,
                }));
              }}
            >
              <option value="system">{pt("net.modeSystem")}</option>
              <option value="direct">{pt("net.modeDirect")}</option>
              <option value="custom">{pt("net.modeCustom")}</option>
              <option value="builtin">{pt("net.modeBuiltin")}</option>
            </Select>
          </div>
        </div>

        {cfg.network_mode === "builtin" && (
          <div className="proSettingRow">
            <div className="proSettingMeta">
              <label className="proSettingLabel" htmlFor="builtin-proxy-node">{pt("net.builtinNode")}</label>
              <div className="proSettingSub">{builtinNodes.length ? pt("net.builtinDesc") : pt("net.builtinEmpty")}</div>
            </div>
            <div className="proSettingCtrl" style={{ width: 210 }}>
              <Select
                id="builtin-proxy-node"
                value={cfg.builtin_node_id ?? ""}
                onChange={(e) => {
                  setProxyCheck(null);
                  setCfg((c) => ({ ...c, builtin_node_id: e.target.value || null }));
                }}
              >
                <option value="">{pt("net.builtinSelect")}</option>
                {builtinNodes.map((node) => (
                  <option key={node.id} value={node.id}>{node.name} · {node.protocol}</option>
                ))}
              </Select>
            </div>
          </div>
        )}

        {cfg.network_mode === "custom" && (
          <div
            style={{
              padding: "10px 12px",
              marginBottom: 8,
              borderRadius: 7,
              border: "1px solid var(--line)",
              background: "var(--surface)",
            }}
          >
            <div className="proFieldGrid3">
              <div className="proFieldStack">
                <label>{pt("net.customKind")}</label>
                <Select
                  value={cfg.custom_proxy_kind}
                  onChange={(e) =>
                    setCfg((c) => ({
                      ...c,
                      custom_proxy_kind: e.target.value as ClientNetworkSettings["custom_proxy_kind"],
                    }))
                  }
                >
                  <option value="http">HTTP</option>
                  <option value="https">HTTPS</option>
                  <option value="socks5">SOCKS5</option>
                </Select>
              </div>
              <div className="proFieldStack">
                <label>{pt("net.customHost")}</label>
                <input
                  value={cfg.custom_proxy_host}
                  placeholder="127.0.0.1"
                  onChange={(e) => setCfg((c) => ({ ...c, custom_proxy_host: e.target.value }))}
                />
              </div>
              <div className="proFieldStack">
                <label>{pt("net.customPort")}</label>
                <input
                  type="number"
                  min={1}
                  max={65535}
                  value={cfg.custom_proxy_port || ""}
                  placeholder="7890"
                  onChange={(e) =>
                    setCfg((c) => ({ ...c, custom_proxy_port: Number(e.target.value || 0) }))
                  }
                />
              </div>
            </div>
            <div className="proFieldGrid2" style={{ marginTop: 8 }}>
              <div className="proFieldStack">
                <label>{pt("net.customUser")}</label>
                <input
                  value={cfg.custom_proxy_username}
                  autoComplete="off"
                  onChange={(e) => setCfg((c) => ({ ...c, custom_proxy_username: e.target.value }))}
                />
              </div>
              <div className="proFieldStack">
                <label>{pt("net.customPass")}</label>
                <input
                  type="password"
                  value={cfg.custom_proxy_password}
                  autoComplete="off"
                  onChange={(e) => setCfg((c) => ({ ...c, custom_proxy_password: e.target.value }))}
                />
              </div>
            </div>
          </div>
        )}

        <div className="proSettingRow">
          <div className="proSettingMeta">
            <div className="proSettingLabel">{pt("net.compatMode")}</div>
            <div className="proSettingSub">{pt("net.compatModeDesc")}</div>
          </div>
          <div className="proSettingCtrl">
            <Switch
              checked={cfg.compat_mode}
              label={pt("net.compatMode")}
              onChange={(checked) => setCfg((c) => ({ ...c, compat_mode: checked }))}
            />
          </div>
        </div>

        <div className="proSettingRow">
          <div className="proSettingMeta">
            <div className="proSettingLabel">
              {pt("net.checkLocal")}{" "}
              <span className={`proBadge ${cfg.network_mode === "direct" ? "ok" : ""}`}>
                {pt("net.badgeDirect")}
              </span>
            </div>
            <div className="proSettingSub">{pt("net.checkLocalDesc")}</div>
          </div>
          <div className="proSettingCtrl">
            <button type="button" disabled={checkingLocal || cfg.network_mode === "builtin"} onClick={() => void runCheckLocal()}>
              <Icon name="probe" size={14} />{" "}
              {checkingLocal ? pt("net.checkingBtn") : pt("net.checkBtn")}
            </button>
          </div>
        </div>
        {localCheck && (
          <div className={`proCheckCard ${localCheck.ok ? "ok" : "bad"}`} style={{ marginBottom: 8 }}>
            {localCheck.ok ? (
              <div className="proCheckCardHead">
                <span>
                  {localCheck.country_code ? <span className="flag">{flag(localCheck.country_code)}</span> : null}{" "}
                  <strong>
                    {[localCheck.country_code || localCheck.country, localCheck.city]
                      .filter(Boolean)
                      .join("/")}
                  </strong>{" "}
                  <span className="mono">({localCheck.ip})</span>
                  {localCheck.org ? <span className="muted"> · {localCheck.org}</span> : null}
                </span>
                {localCheck.latency_ms != null && (
                  <span className="proxyLatency">{localCheck.latency_ms} ms</span>
                )}
              </div>
            ) : (
              <div>{localCheck.error}</div>
            )}
          </div>
        )}

        <div className="proSettingRow">
          <div className="proSettingMeta">
            <div className="proSettingLabel">
              {pt("net.checkProxy")}{" "}
              <span className={`proBadge ${cfg.network_mode !== "direct" ? "ok" : ""}`}>
                {cfg.network_mode === "custom"
                  ? pt("net.badgeCustomProxy")
                  : cfg.network_mode === "builtin"
                    ? pt("net.modeBuiltin")
                  : cfg.network_mode === "system"
                    ? pt("net.badgeSysProxy")
                    : pt("net.badgeProxyAny")}
              </span>
            </div>
            <div className="proSettingSub">
              {cfg.network_mode === "custom"
                ? pt("net.checkProxyDescCustom")
                : cfg.network_mode === "builtin"
                  ? pt("net.builtinDesc")
                : cfg.network_mode === "direct"
                  ? pt("net.checkProxyDescDirect")
                  : pt("net.checkProxyDescSystem")}
            </div>
          </div>
          <div className="proSettingCtrl">
            <button
              type="button"
              disabled={checkingProxy || cfg.network_mode === "direct" ||
                (cfg.network_mode === "builtin" && (!savedBuiltinNode || cfg.builtin_node_id !== savedBuiltinNode))}
              title={cfg.network_mode === "direct" ? pt("net.checkProxyDescDirect") : undefined}
              onClick={() => void runCheckProxy()}
            >
              <Icon name="probe" size={14} />{" "}
              {checkingProxy ? pt("net.checkingBtn") : pt("net.checkBtn")}
            </button>
          </div>
        </div>
        {proxyCheck && (
          <div
            className={`proCheckCard ${proxyCheck.ok ? "ok" : "bad"}`}
            style={{ marginBottom: 8 }}
          >
            {proxyCheck.ok ? (
              <>
                <div className="proCheckCardHead">
                  <span>
                    {proxyCheck.country_code ? <span className="flag">{flag(proxyCheck.country_code)}</span> : null}{" "}
                    <strong>
                      {[proxyCheck.country_code || proxyCheck.country, proxyCheck.city]
                        .filter(Boolean)
                        .join("/")}
                    </strong>{" "}
                    <span className="mono">({proxyCheck.ip})</span>
                    {proxyCheck.org ? <span className="muted"> · {proxyCheck.org}</span> : null}
                  </span>
                  {proxyCheck.latency_ms != null && (
                    <span className="proxyLatency">{proxyCheck.latency_ms} ms</span>
                  )}
                </div>
                {proxyCheck.proxy_used && (
                  <div className="muted small" style={{ marginTop: 4 }}>
                    {pt("net.proxyEndpoint")}: <span className="mono">{proxyCheck.proxy_used}</span>
                    {proxyCheck.source ? ` (${proxyCheck.source})` : ""}
                    {proxyCheck.tcp_latency_ms != null ? ` · TCP ${proxyCheck.tcp_latency_ms} ms` : ""}
                  </div>
                )}
              </>
            ) : (
              <div>
                <div>{proxyCheck.error ?? pt("net.sysProxyOff")}</div>
                {proxyCheck.proxy_used && (
                  <div className="muted small" style={{ marginTop: 4 }}>
                    {pt("net.proxyEndpoint")}: <span className="mono">{proxyCheck.proxy_used}</span>
                    {proxyCheck.source ? ` (${proxyCheck.source})` : ""}
                  </div>
                )}
              </div>
            )}
          </div>
        )}

        <div className="proSettingRow">
          <div className="proSettingMeta">
            <div className="proSettingLabel">{pt("net.autoCheckIp")}</div>
            <div className="proSettingSub">{pt("net.autoCheckIpDesc")}</div>
          </div>
          <div className="proSettingCtrl">
            <Switch
              checked={cfg.auto_check_proxy_ip}
              label={pt("net.autoCheckIp")}
              onChange={(checked) => setCfg((c) => ({ ...c, auto_check_proxy_ip: checked }))}
            />
          </div>
        </div>
      </div>

      <div className="proSection">
        <div className="proSectionHead">
          <span className="proSectionTitle">{pt("net.gwSection")}</span>
          <span className={`proBadge ${gwStatus?.running ? "ok" : "warn"}`}>
            {gwStatus?.running
              ? `${pt("sub.gwRunning")} (${gwStatus.listen_addr ?? `127.0.0.1:${gwStatus.port}`})`
              : pt("sub.gwStopped")}
          </span>
        </div>

        <div className="proSwitchGroup" style={{ marginBottom: 10 }}>
          <SwitchRow
            title={pt("net.gwAutoStart")}
            description={pt("net.gwAutoStartDesc")}
            checked={cfg.gateway_auto_start}
            onChange={(checked) => {
              const next = buildDraft({ gateway_auto_start: checked });
              setCfg(next);
              void persist(next);
            }}
          />
        </div>

        <div className="row" style={{ justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
          <span className="muted small" style={{ flex: 1, minWidth: 220 }}>
            {pt("net.gwFailClosedExplain")}
          </span>
          <div className="row" style={{ gap: 6 }}>
            {!gwStatus?.running ? (
              <button type="button" className="primary" disabled={gwBusy} onClick={() => void toggleGateway("start")}>
                {pt("sub.gwStart")}
              </button>
            ) : (
              <button
                type="button"
                className="ghost"
                disabled={gwBusy || (gwStatus.active_profiles ?? 0) > 0}
                title={(gwStatus.active_profiles ?? 0) > 0 ? pt("sub.gwStopBusyHint") : undefined}
                onClick={() => void toggleGateway("stop")}
              >
                {pt("sub.gwStop")}
              </button>
            )}
            <button type="button" className="ghost" disabled={gwBusy} onClick={() => void toggleGateway("refresh")}>
              <Icon name="refresh" size={13} />
            </button>
          </div>
        </div>
      </div>

      <div className="proSection">
        <div className="proSectionHead">
          <span className="proSectionTitle">{pt("net.isoSection")}</span>
          {isoStatus && (
            <span
              className={`proBadge ${
                isoStatus.strict_enabled
                  ? isoStatus.wfp_available
                    ? "ok"
                    : "bad"
                  : "warn"
              }`}
            >
              {isoStatus.strict_enabled
                ? isoStatus.wfp_available
                  ? pt("net.isoModeStrictReady")
                  : pt("net.isoModeStrictBlocked")
                : pt("net.isoModePortable")}
            </span>
          )}
        </div>

        <div className="proSwitchGroup" style={{ marginBottom: 10 }}>
          <SwitchRow
            title={pt("net.isoStrictToggle")}
            description={pt("net.isoStrictToggleDesc")}
            checked={Boolean(cfg.strict_system_isolation)}
            onChange={(checked) => {
              const next = buildDraft({ strict_system_isolation: checked });
              setCfg(next);
              void persist(next);
            }}
          />
        </div>

        <div className="row" style={{ justifyContent: "space-between", gap: 10, flexWrap: "wrap" }}>
          <div className="muted small" style={{ flex: 1, minWidth: 220 }}>
            {isoStatus && (
              <div>
                {isoStatus.elevated ? pt("net.isoPrivAdmin") : pt("net.isoPrivUser")}
                {" · "}
                {pt("net.isoActiveCount")}: {isoStatus.active_wfp_profiles}
              </div>
            )}
            {isoStatus?.reason && (
              <div style={{ marginTop: 4 }}>{isoStatus.reason}</div>
            )}
          </div>
          <button
            type="button"
            className="ghost"
            disabled={isoBusy}
            onClick={() => void refreshIsolationStatus()}
          >
            <Icon name="refresh" size={13} />
          </button>
        </div>
      </div>

      <div className="proSection">
        <div className="proSectionHead">
          <span className="proSectionTitle">{pt("net.channelSection")}</span>
        </div>

        <div className="proSettingRow">
          <div className="proSettingMeta">
            <div className="proSettingLabel">{pt("net.channelLabel")}</div>
            <div className="proSettingSub">{pt("net.channelDesc")}</div>
          </div>
          <div className="proSettingCtrl" style={{ width: 230 }}>
            <Select
              value={cfg.ip_check_channel}
              onChange={(e) =>
                setCfg((c) => ({
                  ...c,
                  ip_check_channel: e.target.value as ClientNetworkSettings["ip_check_channel"],
                }))
              }
            >
              <option value="auto">{pt("net.chAuto")}</option>
              <option value="ipwho">{pt("net.chIpWho")}</option>
              <option value="ipinfo">{pt("net.chIpInfo")}</option>
              <option value="ipapi">{pt("net.chIpApi")}</option>
              <option value="ipapico">{pt("net.chIpApiCo")}</option>
              <option value="custom">{pt("net.chCustom")}</option>
            </Select>
          </div>
        </div>

        {cfg.ip_check_channel === "custom" && (
          <div className="proFieldStack" style={{ marginTop: 8, marginBottom: 8 }}>
            <label>{pt("net.chCustomUrl")}</label>
            <input
              value={cfg.ip_check_custom_url}
              placeholder="https://ipwho.is/"
              onChange={(e) => setCfg((c) => ({ ...c, ip_check_custom_url: e.target.value }))}
            />
          </div>
        )}

        <div className="proFieldStack" style={{ marginTop: 10 }}>
          <label>{pt("net.whitelistLabel")}</label>
          <textarea
            rows={3}
            value={whitelistText}
            spellCheck={false}
            placeholder={"localhost\n127.0.0.1\n*.internal.lan"}
            onChange={(e) => setWhitelistText(e.target.value)}
          />
          <p className="hint" style={{ margin: 0 }}>{pt("net.whitelistDesc")}</p>
        </div>
      </div>

      <div className="row" style={{ marginTop: 12, gap: 10 }}>
        <button
          type="button"
          className="primary"
          disabled={saving}
          onClick={() => void persist(buildDraft())}
        >
          {saving ? pt("net.savingBtn") : pt("net.saveBtn")}
        </button>
        {savedMsg && <span className="proBadge ok">{savedMsg}</span>}
        {error && <span className="error">{error}</span>}
      </div>
    </>
  );
}
