// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  api,
  type ClientNetworkSettings,
  type Credential,
  type LocalNetworkCheckResult,
  type Profile,
  type ProfileGatewayBinding,
  type SubscriptionNodeRow,
} from "../api";
import { flag } from "../flag";
import { useI18n } from "../i18n";
import { clientNetModeKey, useProI18n } from "../i18nPro";
import { platformOf } from "../platform";
import type { ProxyAction, ProxyExit } from "../proxyAction";
import { Icon, type IconName } from "./Icon";

export type NetKind = "proxy" | "gateway" | "chain" | "direct" | "none";
export type NetStatus = "ok" | "fail" | "pending" | "unchecked";
type Stage = "window" | "proxy" | "account";

export interface NetworkChipProps {
  p: Profile;
  running?: boolean;
  gw?: ProfileGatewayBinding;
  primaryNode?: SubscriptionNodeRow;
  landingNode?: SubscriptionNodeRow;
  check?: ProxyAction;
  rotation?: ProxyAction;
  gwCheck?: ProxyAction;
  directCheck?: ProxyAction;
  clientNet?: ClientNetworkSettings | null;
  clientNetCheck?: LocalNetworkCheckResult | null;
  exit: ProxyExit | null;
  shared: number;
  canReveal: boolean;
  busy: boolean;
  onEditWindow?: () => void;
  onEditDevice?: () => void;
  onEdit?: () => void;
  onEditAccount?: () => void;
  onCheck?: () => void;
  onRotate?: () => void;
  onDetail?: () => void;
}

function deriveKind(p: Profile, gw?: ProfileGatewayBinding): NetKind {
  if (p.proxy) return "proxy";
  if (gw) return gw.mode === "chain" ? "chain" : "gateway";
  return p.allow_no_proxy ? "direct" : "none";
}

function deriveStatus(
  kind: NetKind,
  opts: {
    check?: ProxyAction;
    rotation?: ProxyAction;
    gwCheck?: ProxyAction;
    directCheck?: ProxyAction;
    clientNet?: ClientNetworkSettings | null;
    clientNetCheck?: LocalNetworkCheckResult | null;
    exit: ProxyExit | null;
    gw?: ProfileGatewayBinding;
    primaryNode?: SubscriptionNodeRow;
  },
): NetStatus {
  const { check, rotation, gwCheck, directCheck, clientNet, clientNetCheck, exit, gw, primaryNode } = opts;
  if (kind === "proxy") {
    if (check?.status === "pending" || rotation?.status === "pending") return "pending";
    if (check?.status === "error" || rotation?.status === "error") return "fail";
    if (check?.status === "ok") return "ok";
    if (exit?.ip || exit?.country) return "ok";
    return "unchecked";
  }
  if (kind === "gateway" || kind === "chain") {
    if (gwCheck?.status === "pending") return "pending";
    if (gwCheck?.status === "error") return "fail";
    if (gwCheck?.status === "ok") return "ok";
    if (primaryNode?.status === "failed") return "fail";
    if (primaryNode?.status === "healthy" || !!gw?.expected_ip) return "ok";
    return "unchecked";
  }
  if (directCheck?.status === "pending") return "pending";
  if (directCheck?.status === "error") return "fail";
  if (directCheck?.status === "ok") return "ok";
  if (kind === "direct") {
    if (clientNetCheck && !clientNetCheck.ok && clientNet?.network_mode !== "direct") {
      return "fail";
    }
    return "ok";
  }
  return "unchecked";
}

function deriveOs(personaId: string): {
  icon: IconName;
  label: string;
  tone: "win" | "mac" | "android" | "other";
} {
  if (/^win/i.test(personaId)) return { icon: "windows", label: "Windows", tone: "win" };
  if (/^mac/i.test(personaId)) return { icon: "apple", label: "macOS", tone: "mac" };
  if (/^android/i.test(personaId)) return { icon: "android", label: "Android", tone: "android" };
  if (/^(linux|ubuntu)/i.test(personaId)) return { icon: "laptop", label: "Linux", tone: "other" };
  return { icon: "laptop", label: personaId, tone: "other" };
}

function kernelLabelFor(p: Profile): string {
  const kid = p.kernel_id || "fury-chromium-158";
  if (kid.startsWith("camoufox")) return `Camoufox ${kid.replace("camoufox-", "")}`;
  return `Chrome ${kid.replace("fury-chromium-", "")}`;
}

type Place = { left: number; anchorTop: number; anchorBottom: number; up: boolean };

function computePlace(el: HTMLElement): Place {
  const r = el.getBoundingClientRect();
  return {
    left: Math.max(8, Math.min(r.left, window.innerWidth - 336)),
    anchorTop: r.top,
    anchorBottom: r.bottom,
    up: r.bottom + 280 > window.innerHeight && r.top > 280,
  };
}

export function NetworkChip(props: NetworkChipProps) {
  const {
    p,
    running = false,
    gw,
    primaryNode,
    landingNode,
    check,
    rotation,
    gwCheck,
    directCheck,
    clientNet,
    clientNetCheck,
    exit,
    shared,
    canReveal,
    busy,
    onEditWindow,
    onEditDevice,
    onEdit,
    onEditAccount,
    onCheck,
    onRotate,
    onDetail,
  } = props;

  const { t } = useI18n();
  const { pt } = useProI18n();

  const kind = deriveKind(p, gw);
  const status = deriveStatus(kind, { check, rotation, gwCheck, directCheck, clientNet, clientNetCheck, exit, gw, primaryNode });
  const os = deriveOs(p.persona_id);
  const kernelLabel = kernelLabelFor(p);
  const platform = platformOf(p.start_urls);
  const startUrls = (p.start_urls ?? []).map((u) => u.trim()).filter(Boolean);

  const clientExit = kind === "direct" && clientNetCheck?.ok ? clientNetCheck : null;
  const appNetModeText = (() => {
    const base = pt(clientNetModeKey(clientNet?.network_mode));
    if (clientNet?.network_mode === "custom" && clientNet.custom_proxy_host && clientNet.custom_proxy_port) {
      return `${base} (${clientNet.custom_proxy_kind}://${clientNet.custom_proxy_host}:${clientNet.custom_proxy_port})`;
    }
    return base;
  })();

  const country =
    kind === "proxy"
      ? exit?.country ?? null
      : kind === "gateway" || kind === "chain"
        ? gwCheck?.exit?.country ?? gw?.expected_country ?? landingNode?.country_code ?? primaryNode?.country_code ?? null
        : directCheck?.exit?.country ?? (clientExit ? (clientExit.country_code || clientExit.country) : null);
  const city =
    kind === "direct" || kind === "none"
      ? directCheck?.exit?.city ?? clientExit?.city ?? null
      : null;
  const ip =
    kind === "proxy"
      ? exit?.ip ?? null
      : kind === "gateway" || kind === "chain"
        ? gwCheck?.exit?.ip ?? gw?.expected_ip ?? landingNode?.exit_ip ?? primaryNode?.exit_ip ?? null
        : directCheck?.exit?.ip ?? clientExit?.ip ?? null;
  const latency =
    kind === "proxy"
      ? check?.ms ?? null
      : kind === "gateway" || kind === "chain"
        ? gwCheck?.ms ?? primaryNode?.latency_ms ?? null
        : directCheck?.ms ?? clientExit?.latency_ms ?? null;

  const flagGlyph = country ? flag(country) : "";

  const isProxied = kind === "proxy" || kind === "gateway" || kind === "chain";
  const isFlowActive = running && isProxied && status === "ok";
  const wireState = isFlowActive ? "flow" : status === "fail" ? "fail" : "idle";
  const wireClass = `netWire netWire-${wireState}`;

  const chipRef = useRef<HTMLDivElement>(null);
  const winRef = useRef<HTMLButtonElement>(null);
  const proxyRef = useRef<HTMLButtonElement>(null);
  const accRef = useRef<HTMLButtonElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const openTimer = useRef<number | null>(null);
  const closeTimer = useRef<number | null>(null);

  const [activeStage, setActiveStage] = useState<Stage | null>(null);
  const [place, setPlace] = useState<Place | null>(null);

  const [logins, setLogins] = useState<Credential[]>([]);
  const [loginsState, setLoginsState] = useState<"idle" | "loading" | "loaded" | "error">("idle");

  useEffect(() => {
    setLogins([]);
    setLoginsState("idle");
  }, [p.id]);

  const anchorFor = (stage: Stage): HTMLElement | null => {
    if (stage === "window") return winRef.current;
    if (stage === "proxy") return proxyRef.current;
    return accRef.current;
  };

  const clearTimers = () => {
    if (openTimer.current !== null) {
      window.clearTimeout(openTimer.current);
      openTimer.current = null;
    }
    if (closeTimer.current !== null) {
      window.clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
  };

  const openStageNow = (stage: Stage) => {
    const el = anchorFor(stage) ?? chipRef.current;
    if (!el) return;
    setPlace(computePlace(el));
    setActiveStage(stage);
  };

  const enterStage = (stage: Stage) => {
    if (closeTimer.current !== null) {
      window.clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
    if (activeStage !== null) {
      if (openTimer.current !== null) {
        window.clearTimeout(openTimer.current);
        openTimer.current = null;
      }
      openStageNow(stage);
      return;
    }
    if (openTimer.current !== null) {
      window.clearTimeout(openTimer.current);
    }
    openTimer.current = window.setTimeout(() => {
      openTimer.current = null;
      openStageNow(stage);
    }, 120);
  };

  const keepOpen = () => {
    if (closeTimer.current !== null) {
      window.clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
  };

  const scheduleClose = () => {
    if (openTimer.current !== null) {
      window.clearTimeout(openTimer.current);
      openTimer.current = null;
    }
    if (closeTimer.current !== null) return;
    closeTimer.current = window.setTimeout(() => {
      closeTimer.current = null;
      setActiveStage(null);
    }, 180);
  };

  useEffect(() => () => clearTimers(), []);

  useEffect(() => {
    if (!activeStage) return;
    const onScroll = () => {
      clearTimers();
      setActiveStage(null);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        clearTimers();
        setActiveStage(null);
      }
    };
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [activeStage]);

  // Lazy-fetch saved credentials only when hovering/focusing Stage 3 for the first time.
  useEffect(() => {
    if (activeStage !== "account" || loginsState !== "idle") return;
    let alive = true;
    setLoginsState("loading");
    api.credentials(p.id).then(
      (rows) => {
        if (!alive) return;
        setLogins(rows);
        setLoginsState("loaded");
      },
      () => {
        if (!alive) return;
        setLogins([]);
        setLoginsState("error");
      },
    );
    return () => {
      alive = false;
    };
  }, [activeStage, loginsState, p.id]);

  const kindLabel =
    kind === "proxy"
      ? pt("nc.kindProxy")
      : kind === "gateway"
        ? pt("nc.kindGateway")
        : kind === "chain"
          ? pt("nc.kindChain")
          : kind === "direct"
            ? pt("nc.kindDirect")
            : pt("nc.kindNone");

  const statusLabel =
    status === "ok"
      ? pt("nc.stOk")
      : status === "fail"
        ? pt("nc.stFail")
        : status === "pending"
          ? pt("nc.stPending")
          : pt("nc.stUnchecked");

  const badgeTone =
    status === "ok"
      ? "ok"
      : status === "fail"
        ? "danger"
        : status === "pending" || kind === "none"
          ? "warn"
          : "";

  const isChecking = status === "pending";

  return (
    <>
      <div
        ref={chipRef}
        className={`netChip${isFlowActive ? " netChip-active" : ""}`}
        onMouseLeave={scheduleClose}
      >
        {/* Stage 1: Window setup (OS / Kernel / Persona) */}
        <button
          ref={winRef}
          type="button"
          className={`netStage netStage-win netOsTone-${os.tone}`}
          aria-label={pt("nc.clickWindow")}
          onMouseEnter={() => enterStage("window")}
          onFocus={() => openStageNow("window")}
          onBlur={scheduleClose}
          onClick={(e) => {
            e.stopPropagation();
            clearTimers();
            setActiveStage(null);
            onEditWindow?.();
          }}
        >
          <Icon name={os.icon} size={14} />
        </button>

        {/* Data stream Wire 1 */}
        <span className={`${wireClass} netWire-1`} aria-hidden="true">
          <span className="netWireTrack" />
          {wireState === "fail" && <span className="netWireBreak">×</span>}
        </span>

        {/* Stage 2: Proxy / Gateway node */}
        <button
          ref={proxyRef}
          type="button"
          className={`netNode netNode-${kind} netSt-${status}`}
          aria-label={onEdit ? pt("nc.clickEdit") : pt("nc.detail")}
          onMouseEnter={() => enterStage("proxy")}
          onFocus={() => openStageNow("proxy")}
          onBlur={scheduleClose}
          onClick={(e) => {
            e.stopPropagation();
            clearTimers();
            setActiveStage(null);
            if (onEdit) onEdit();
            else onDetail?.();
          }}
        >
          {isProxied && status !== "fail" && flagGlyph ? (
            <span className="flag">{flagGlyph}</span>
          ) : status === "fail" ? (
            <Icon name="globe" size={15} />
          ) : kind === "direct" || kind === "none" ? (
            <Icon name="router" size={16} />
          ) : (
            <Icon name="globe" size={15} />
          )}
          <span className="netDot" />
          {(kind === "gateway" || kind === "chain") && (
            <span className="netGwMark">{kind === "chain" ? "⛓" : "GW"}</span>
          )}
        </button>

        {/* Data stream Wire 2 */}
        <span className={`${wireClass} netWire-2`} aria-hidden="true">
          <span className="netWireTrack" />
          {wireState === "fail" && <span className="netWireBreak">×</span>}
        </span>

        {/* Stage 3: Target account / platform */}
        <button
          ref={accRef}
          type="button"
          className={`netStage netStage-acc${status === "fail" ? " netStage-dim" : ""}`}
          aria-label={pt("nc.clickAccount")}
          onMouseEnter={() => enterStage("account")}
          onFocus={() => openStageNow("account")}
          onBlur={scheduleClose}
          onClick={(e) => {
            e.stopPropagation();
            clearTimers();
            setActiveStage(null);
            if (onEditAccount) onEditAccount();
            else onEditWindow?.();
          }}
        >
          {platform ? (
            <span
              className="netAccBadge"
              style={{
                background: `hsl(${platform.hue} 45% 30%)`,
                color: `hsl(${platform.hue} 80% 88%)`,
              }}
            >
              {platform.mark}
            </span>
          ) : (
            <Icon name="plus" size={14} />
          )}
        </button>

        {onCheck && (
          <button
            type="button"
            className={`netQuick netSt-${status}`}
            title={pt("tbl.checkProxy")}
            aria-label={pt("tbl.checkProxy")}
            disabled={busy || isChecking}
            onMouseEnter={scheduleClose}
            onClick={(e) => {
              e.stopPropagation();
              onCheck();
            }}
          >
            <Icon name="probe" size={13} />
          </button>
        )}
      </div>

      {activeStage &&
        place &&
        createPortal(
          <div
            ref={cardRef}
            className="netCard"
            style={{
              left: place.left,
              ...(place.up
                ? { bottom: window.innerHeight - place.anchorTop + 6 }
                : { top: place.anchorBottom + 6 }),
            }}
            onMouseEnter={keepOpen}
            onMouseLeave={scheduleClose}
            onFocus={keepOpen}
            onBlur={scheduleClose}
          >
            {activeStage === "window" && (
              <>
                <div className="netCardHead">
                  <span className="netCardTitle">{pt("nc.stageWindow")}</span>
                  <span className={`proBadge ${running ? "ok" : ""}`.trim()}>
                    {running ? t("row.openHere") : t("row.idle")}
                  </span>
                </div>
                <dl className="netKv">
                  <dt>{pt("nc.os")}</dt>
                  <dd>{os.label}</dd>
                  <dt>{pt("nc.kernel")}</dt>
                  <dd className="mono">{kernelLabel}</dd>
                  <dt>{pt("nc.persona")}</dt>
                  <dd className="mono">{p.persona_id}</dd>
                  <dt>{pt("nc.timezone")}</dt>
                  <dd className="mono">{p.timezone ?? pt("nc.followExit")}</dd>
                  <dt>{pt("nc.webrtc")}</dt>
                  <dd className="mono">{p.overrides?.webrtc ?? "disable_non_proxied_udp"}</dd>
                </dl>
                {(onEditWindow || onEditDevice) && (
                  <div className="netCardActions">
                    {onEditWindow && (
                      <button
                        type="button"
                        className="ghost"
                        disabled={busy}
                        onClick={() => {
                          clearTimers();
                          setActiveStage(null);
                          onEditWindow();
                        }}
                      >
                        {pt("nc.editWindow")}
                      </button>
                    )}
                    {onEditDevice && (
                      <button
                        type="button"
                        className="ghost"
                        disabled={busy}
                        onClick={() => {
                          clearTimers();
                          setActiveStage(null);
                          onEditDevice();
                        }}
                      >
                        {pt("nc.editDevice")}
                      </button>
                    )}
                  </div>
                )}
              </>
            )}

            {activeStage === "proxy" && (
              <>
                <div className="netCardHead">
                  <span className="netCardTitle">{kindLabel}</span>
                  <span className={`proBadge ${badgeTone}`.trim()}>
                    {statusLabel}
                    {status === "ok" && latency != null ? ` · ${latency} ms` : ""}
                  </span>
                </div>

                <div className={`netShieldBar ${kind === "direct" || kind === "none" ? "warn" : "ok"}`}>
                  <Icon name="shield" size={13} />
                  <span>
                    {kind === "direct"
                      ? pt("nc.directWarn")
                      : kind === "none"
                        ? pt("nc.noProxyGuard")
                        : pt("nc.failClosed")}
                  </span>
                </div>

                <dl className="netKv">
                  {kind === "proxy" && p.proxy && (
                    <>
                      {p.proxy.name && (
                        <>
                          <dt>{pt("nc.name")}</dt>
                          <dd className="mono">{p.proxy.name}</dd>
                        </>
                      )}
                      {p.proxy.display && (
                        <>
                          <dt>{pt("nc.address")}</dt>
                          <dd className="mono">{p.proxy.display}</dd>
                        </>
                      )}
                      {ip && (
                        <>
                          <dt>{pt("nc.exitIp")}</dt>
                          <dd className="mono">{ip}</dd>
                        </>
                      )}
                      {country && (
                        <>
                          <dt>{pt("nc.country")}</dt>
                          <dd>
                            {flagGlyph && <span className="flag">{flagGlyph} </span>}
                            {country}
                          </dd>
                        </>
                      )}
                      {latency != null && (
                        <>
                          <dt>{pt("nc.latency")}</dt>
                          <dd className="mono">{latency} ms</dd>
                        </>
                      )}
                    </>
                  )}

                  {(kind === "gateway" || kind === "chain") && gw && (
                    <>
                      <dt>{pt("nc.primary")}</dt>
                      <dd className="mono">{primaryNode?.name ?? gw.routing_policy}</dd>
                      {kind === "chain" && landingNode && (
                        <>
                          <dt>{pt("nc.landing")}</dt>
                          <dd className="mono">{landingNode.name}</dd>
                        </>
                      )}
                      <dt>{pt("nc.policy")}</dt>
                      <dd className="mono">{gw.routing_policy}</dd>
                      {ip && (
                        <>
                          <dt>{pt("nc.exitIp")}</dt>
                          <dd className="mono">{ip}</dd>
                        </>
                      )}
                      {country && (
                        <>
                          <dt>{pt("nc.country")}</dt>
                          <dd>
                            {flagGlyph && <span className="flag">{flagGlyph} </span>}
                            {country}
                          </dd>
                        </>
                      )}
                      {latency != null && (
                        <>
                          <dt>{pt("nc.latency")}</dt>
                          <dd className="mono">{latency} ms</dd>
                        </>
                      )}
                    </>
                  )}

                  {(kind === "direct" || kind === "none") && (
                    <>
                      <dt>{pt("nc.appNetMode")}</dt>
                      <dd>{appNetModeText}</dd>
                      {ip && (
                        <>
                          <dt>{pt("nc.exitIp")}</dt>
                          <dd className="mono">{ip}</dd>
                        </>
                      )}
                      {(country || city) && (
                        <>
                          <dt>{pt("nc.country")}</dt>
                          <dd>
                            {flagGlyph && <span className="flag">{flagGlyph} </span>}
                            {[country, city].filter(Boolean).join(" / ")}
                          </dd>
                        </>
                      )}
                      {latency != null && (
                        <>
                          <dt>{pt("nc.latency")}</dt>
                          <dd className="mono">{latency} ms</dd>
                        </>
                      )}
                    </>
                  )}

                  <dt>{pt("nc.os")}</dt>
                  <dd>{os.label}</dd>
                </dl>

                {(kind === "direct" || kind === "none") && (
                  <div className="muted small netCardNote">
                    {kind === "direct" ? pt("tbl.directBadge") : pt("tbl.noProxyBadge")}
                  </div>
                )}

                {kind === "proxy" && !canReveal && (
                  <div className="muted small netCardNote">{t("row.masked")}</div>
                )}
                {kind === "proxy" && shared >= 2 && (
                  <div className="warn small netCardNote">{t("row.sharedExit", { n: shared })}</div>
                )}
                {kind === "proxy" && !ip && !country && status === "unchecked" && canReveal && (
                  <div className="muted small netCardNote">{t("row.proxyUnchecked")}</div>
                )}

                {check?.status === "error" && (
                  <div className="warn small netCardNote">
                    <div>{t(check.errorCode === "noIp" ? "px.checkNoIp" : "px.checkBad")}</div>
                    {check.error && <div className="netCardErr">{check.error}</div>}
                  </div>
                )}
                {rotation?.status === "error" && (
                  <div className="warn small netCardNote netCardErr">
                    {rotation.error ?? t("px.rotateFailed")}
                  </div>
                )}
                {gwCheck?.status === "error" && (
                  <div className="warn small netCardNote netCardErr">
                    {gwCheck.error ?? t("px.checkBad")}
                  </div>
                )}
                {directCheck?.status === "error" && (
                  <div className="warn small netCardNote netCardErr">
                    {directCheck.error ?? t("px.checkBad")}
                  </div>
                )}
                {kind === "direct" && !directCheck && clientNetCheck && !clientNetCheck.ok && clientNet?.network_mode !== "direct" && clientNetCheck.error && (
                  <div className="warn small netCardNote netCardErr">
                    {clientNetCheck.error}
                  </div>
                )}

                {(onCheck || onRotate || onEdit || onDetail) && (
                  <div className="netCardActions">
                    {onCheck && (
                      <button
                        type="button"
                        className="ghost"
                        disabled={busy || isChecking}
                        onClick={() => {
                          keepOpen();
                          onCheck();
                        }}
                      >
                        {isChecking
                          ? t("px.checking")
                          : kind === "direct" || kind === "none"
                            ? pt("nc.checkAppNet")
                            : pt("tbl.checkProxy")}
                      </button>
                    )}
                    {onRotate && (
                      <button
                        type="button"
                        className="ghost"
                        disabled={busy || isChecking}
                        onClick={() => {
                          clearTimers();
                          setActiveStage(null);
                          onRotate();
                        }}
                      >
                        {t("px.rotateNow")}
                      </button>
                    )}
                    {onEdit && (
                      <button
                        type="button"
                        className="ghost"
                        disabled={busy}
                        onClick={() => {
                          clearTimers();
                          setActiveStage(null);
                          onEdit();
                        }}
                      >
                        {pt("nc.edit")}
                      </button>
                    )}
                    {onDetail && (
                      <button
                        type="button"
                        className="ghost"
                        disabled={busy}
                        onClick={() => {
                          clearTimers();
                          setActiveStage(null);
                          onDetail();
                        }}
                      >
                        {pt("nc.detail")}
                      </button>
                    )}
                  </div>
                )}
              </>
            )}

            {activeStage === "account" && (
              <>
                <div className="netCardHead">
                  <span className="netCardTitle">{pt("nc.stageAccount")}</span>
                  {p.status && <span className="proBadge">{p.status}</span>}
                </div>

                <dl className="netKv">
                  {platform && (
                    <>
                      <dt>{pt("nc.platform")}</dt>
                      <dd>{platform.name}</dd>
                    </>
                  )}
                  {startUrls.length > 0 && (
                    <>
                      <dt>{pt("nc.startUrls")}</dt>
                      <dd className="mono">
                        {startUrls.slice(0, 3).map((u, idx) => (
                          <div key={idx}>{u}</div>
                        ))}
                        {startUrls.length > 3 && (
                          <span className="muted">+{startUrls.length - 3}</span>
                        )}
                      </dd>
                    </>
                  )}
                  <dt>{pt("nc.savedLogins")}</dt>
                  <dd>
                    {loginsState === "loading" ? (
                      <span className="muted">{pt("nc.loadingLogins")}</span>
                    ) : logins.length === 0 ? (
                      <span className="muted">{pt("nc.noLogins")}</span>
                    ) : (
                      <>
                        <span className="mono">{logins.length}</span>
                        <div className="muted small">
                          {logins.slice(0, 3).map((c) => (
                            <div key={c.id} className="mono">
                              {c.label || c.site || c.username || "—"}
                            </div>
                          ))}
                        </div>
                      </>
                    )}
                  </dd>
                </dl>

                {startUrls.length === 0 && (
                  <div className="muted small netCardNote">{pt("nc.noStartUrls")}</div>
                )}

                {p.tags.length > 0 && (
                  <div className="tags">
                    {p.tags.map((tg) => (
                      <span key={tg}>{tg}</span>
                    ))}
                  </div>
                )}

                {(onEditAccount || onEditWindow) && (
                  <div className="netCardActions">
                    {onEditAccount && (
                      <button
                        type="button"
                        className="ghost"
                        disabled={busy}
                        onClick={() => {
                          clearTimers();
                          setActiveStage(null);
                          onEditAccount();
                        }}
                      >
                        {pt("nc.manageLogins")}
                      </button>
                    )}
                    {onEditWindow && (
                      <button
                        type="button"
                        className="ghost"
                        disabled={busy}
                        onClick={() => {
                          clearTimers();
                          setActiveStage(null);
                          onEditWindow();
                        }}
                      >
                        {pt("nc.editUrls")}
                      </button>
                    )}
                  </div>
                )}
              </>
            )}
          </div>,
          document.body,
        )}
    </>
  );
}
