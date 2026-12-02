// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

import { useEffect, useMemo, useState, useRef } from "react";
import { useI18n } from "../i18n";
import { clientNetModeKey, useProI18n } from "../i18nPro";
import { spreadPastedProxy } from "../proxyLine";
import { proxyUrl, wgEndpoint } from "../proxyUrl";
import { WireGuardConf } from "./WireGuardConf";
import { SUGGESTED } from "../status";
import {
  api,
  probeEffectiveClientNetwork,
  type ClientNetworkSettings,
  type DomainList,
  type KernelInfo,
  type LocalProxy,
  type MachineOverrides,
  type Persona,
  type Preview,
  type Profile,
  type Project,
  type SubscriptionNodeRow,
} from "../api";
import { Logins } from "./Logins";
import { countryPrefix, flag } from "../flag";
import { ProfileExtensions } from "./ProfileExtensions";
import { Select } from "./Select";
import { SuggestInput } from "./SuggestInput";
import { Switch, SwitchRow } from "./Switch";

// "Logins" only exists for a profile that has been saved: a login belongs to a
// profile id, and there is no id until the first save. Showing an empty tab on
// a new profile would invite somebody to type a password into something that
// cannot store it yet. "Extensions" waits for the first save for the same
// reason: they go into the profile's folder, which does not exist before it.
const TABS = ["General", "Proxy", "Device", "Machine", "Logins", "Extensions", "Advanced"] as const;
const TAB_KEYS = {
  General: "pd.tabGeneral",
  Proxy: "pd.tabProxy",
  Device: "pd.tabDevice",
  Machine: "pd.tabMachine",
  Logins: "pd.tabLogins",
  Extensions: "pd.tabExtensions",
  Advanced: "pd.tabAdvanced",
} as const;
export type Tab = (typeof TABS)[number];
export type ProfileTab = Tab;

/** Creating or editing a profile.
 *
 *  The layout is the argument. On the left is what you choose; on the right is
 *  what the browser will actually claim, recomputed as you type. Every
 *  anti-detect browser on the market lets you assemble a fingerprint from
 *  independent dropdowns and never shows you the result — which is how people
 *  end up with a macOS user agent reporting an NVIDIA renderer. That is not a
 *  weaker disguise; it is a signal, because no real machine looks like that.
 *
 *  So the device is chosen as a whole, from measured machines, and the panel on
 *  the right proves what it produced before anything is saved. */
/** Pick a machine the way the bulk path does: at random, but weighted.
 *
 * The list arrives sorted by how common each machine is, and the default used
 * to be `personas[0]` — the most common one. Which sounds right and is the one
 * thing this catalogue exists to prevent: every profile made from this dialog
 * came out on the same Iris Xe, so every account on the machine shared a GPU, a
 * screen, a font list and an audio latency. A separate proxy and a separate
 * canvas seed do not help when the hardware underneath is identical.
 *
 * Weighted rather than uniform, because the crowd is the point in the other
 * direction too: a profile claiming a machine one person in a thousand owns is
 * conspicuous on its own. Common machines come up more often, and no two
 * profiles have to agree.
 *
 * Mirrors catalogue::pick_weighted, including normalising against the
 * catalogue's own total — the weights are shares of the world's computers and
 * sum to well under one, so an un-normalised draw would fall past the end most
 * of the time and always land on the last entry.
 */
/** What Chrome sends for a country's install, most common first. Offered as a
 *  starting point for the languages box — the same strings the exit table in
 *  shared-rs/src/locale.rs produces, so picking one here claims exactly what a
 *  profile following that exit would have claimed. */
const LANGUAGE_SETS = [
  "en-US, en",
  "en-GB, en-US, en",
  "de-DE, de, en-US, en",
  "fr-FR, fr, en-US, en",
  "es-ES, es, en-US, en",
  "es-419, es, en-US, en",
  "it-IT, it, en-US, en",
  "pt-BR, pt, en-US, en",
  "pt-PT, pt, en-US, en",
  "nl-NL, nl, en-US, en",
  "pl-PL, pl, en-US, en",
  "ru-RU, ru, en-US, en",
  "uk-UA, uk, ru, en-US, en",
  "tr-TR, tr, en-US, en",
  "cs-CZ, cs, en-US, en",
  "ro-RO, ro, en-US, en",
  "sv-SE, sv, en-US, en",
  "ja-JP, ja, en-US, en",
  "ko-KR, ko, en-US, en",
  "zh-CN, zh, en-US, en",
];

/** "ANGLE (NVIDIA, NVIDIA GeForce RTX 4060 Direct3D11 vs_5_0 ps_5_0, D3D11)"
 *  is what the page sees; the card's name is what a person picks by. */
function gpuName(renderer: string): string {
  const metal = /Metal Renderer: ([^,]+)/.exec(renderer);
  if (metal) return metal[1];
  const d3d = /^ANGLE \([^,]+, (.+?) (?:Direct3D|\(0x)/.exec(renderer);
  return d3d ? d3d[1] : renderer;
}

function languageName(tag: string, uiLang: string): string {
  try {
    const name = new Intl.DisplayNames([uiLang], { type: "language" }).of(tag);
    return name && name !== tag ? `${tag} — ${name}` : tag;
  } catch {
    return tag;
  }
}

/** Every IANA zone the WebView knows, for the timezone box's suggestions. */
const TIME_ZONES: string[] = (() => {
  try {
    return (Intl as unknown as { supportedValuesOf(k: string): string[] }).supportedValuesOf("timeZone");
  } catch {
    return [];
  }
})();

/** Drops the keys left undefined, so an untouched profile stores `{}`. */
function compact(o: MachineOverrides): MachineOverrides {
  return Object.fromEntries(Object.entries(o).filter(([, v]) => v !== undefined)) as MachineOverrides;
}

/** The OS this computer runs, as a persona's `os` starts: "macOS" or
 *  "Windows"; null elsewhere. Read from the webview, which is WKWebView on a
 *  Mac and WebView2 on Windows, so it names the real machine.
 *
 *  A machine of another OS is caught: on demo.fingerprint.com on 24.10.2026 a
 *  Windows profile on a Mac and a macOS profile on Windows were both flagged as
 *  an anti-detect browser, the same profiles on their own OS were not. So new
 *  profiles get this OS's machines, they come first in the list, and picking
 *  another says why not (catalogue::pick_weighted_on does the same in bulk). */
export function hostOs(): string | null {
  const ua = navigator.userAgent;
  if (/Macintosh|Mac OS X/.test(ua)) return "macOS";
  if (/Windows/.test(ua)) return "Windows";
  return null;
}
const HOST_OS = hostOs();
const osOf = (p: Persona) => p.os.split(" ")[0];
const foreign = (p: Persona) => HOST_OS !== null && osOf(p) !== HOST_OS;

function pickWeighted(list: Persona[]): string | undefined {
  if (list.length === 0) return undefined;
  const total = list.reduce((sum, p) => sum + (p.weight || 0), 0);
  if (total <= 0) return list[0]?.id;
  let cursor = Math.random() * total;
  for (const p of list) {
    cursor -= p.weight || 0;
    if (cursor < 0) return p.id;
  }
  return list[list.length - 1]?.id;
}

export function ProfileDialog({
  projectId,
  teamProjects,
  localProjects,
  autoCheckProxyIp = true,
  clientNet,
  editing,
  origin,
  canChoose,
  initialTab,
  onClose,
  onSaved,
}: {
  /** Null when Profiles is unfiltered: a new local profile then belongs to
   *  no project, which is a place it can live. It can be filed later. */
  projectId: string | null;
  /** The server's projects this person can see, offered when a new team
   *  profile is made with none open. */
  teamProjects: Project[];
  localProjects?: Project[];
  autoCheckProxyIp?: boolean;
  clientNet?: ClientNetworkSettings | null;
  editing: Profile | null;
  /** Where a NEW profile is made: the open project's world, or the shell's
   *  when no project is open. A team profile has to have a proxy, so the
   *  dialog has to know, to say so before the button. It used to be the
   *  shell's mode alone, and a local project on a shell that was also
   *  connected to a server got the team's rules and the team's proxies
   *  (reported 09.10.2026: "it is not a team profile"). */
  origin: "local" | "team";
  /** No project open and a server connected: either world is a fair answer,
   *  so the person picks it instead of the shell deciding silently. */
  canChoose: boolean;
  /** Where to open: "Proxy" when the launch was refused for having none. */
  initialTab?: Tab;
  onClose: () => void;
  onSaved: () => void;
}) {
  const { t, say } = useI18n();
  const { pt } = useProI18n();
  // The interface language, for naming languages in it.
  const lang = document.documentElement.lang || "en";
  const [tab, setTab] = useState<Tab>(initialTab ?? "General");
  const [where, setWhere] = useState<"local" | "team">(origin);
  // The world this profile lives in, or will: an existing one keeps its own.
  const target = editing ? editing.origin : where;
  // A team profile has to be filed in a project: the server gives access by
  // project and there is no "no project" there. With none open, Profiles
  // unfiltered, the dialog asks for one. Until 28.10.2026 it sent none and
  // the agent refused it after Create, by which point the proxy typed on the
  // Proxy tab had already been saved to the team; a tester met it right after
  // being made admin, with the whole form filled in.
  const [pickedProject, setPickedProject] = useState(
    teamProjects.length === 1 ? teamProjects[0].id : "",
  );
  const [pickedLocalProject, setPickedLocalProject] = useState<string>(
    editing ? (editing.project_id ?? "") : (projectId ?? ""),
  );
  const needsProject = !editing && target === "team" && !projectId;
  const fileIn = editing
    ? (editing.origin === "local" ? (pickedLocalProject || null) : editing.project_id)
    : (target === "local"
        ? (pickedLocalProject || null)
        : (projectId ?? (needsProject ? pickedProject || null : null)));
  const [personas, setPersonas] = useState<Persona[]>([]);
  // The picked machine is chosen at random from twenty-six, so it is usually
  // NOT the one on screen. Selecting a card nobody can see reads as selecting
  // nothing — the list showed six unhighlighted rows while the panel on the
  // right described an RTX 2060 further down.
  const selectedCard = useRef<HTMLButtonElement | null>(null);
  const [proxies, setProxies] = useState<LocalProxy[]>([]);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  // Two clicks, not one: the first shows what a new seed costs, the second
  // does it. A confirmation dialog on top of a dialog reads as an error.
  const [reseedArmed, setReseedArmed] = useState(false);
  const [reseeded, setReseeded] = useState<number | null>(null);
  // "configure" edits the fields below and saves a proxy with the profile;
  // "saved" picks one that already exists. AdsPower's split, and it is the
  // right one: the first proxy anyone adds is added while making a profile, and
  // sending them elsewhere to do it loses whatever they had typed.
  const [proxyMode, setProxyMode] = useState<"configure" | "saved" | "gateway" | "none">(
    editing?.proxy ? "saved" : editing?.allow_no_proxy ? "none" : "configure",
  );
  const [kernels, setKernels] = useState<KernelInfo[]>(() => api.cachedKernels() ?? []);
  const [kernelId, setKernelId] = useState(editing?.kernel_id ?? "");
  const [subNodes, setSubNodes] = useState<SubscriptionNodeRow[]>([]);
  const [activeClientNet, setActiveClientNet] = useState<ClientNetworkSettings | null>(clientNet ?? null);
  const [gwMode, setGwMode] = useState<"direct_node" | "chain">("direct_node");
  const [gwPrimaryId, setGwPrimaryId] = useState("");
  const [gwLandingKind, setGwLandingKind] = useState<"sub_node" | "saved_proxy">("sub_node");
  const [gwLandingNodeId, setGwLandingNodeId] = useState("");
  const [gwLandingProxyId, setGwLandingProxyId] = useState("");
  const [gwStrictUnique, setGwStrictUnique] = useState(true);
  const [gwAntiDrift, setGwAntiDrift] = useState(true);
  const [pxKind, setPxKind] = useState("socks5");
  // What a pasted address answered on, and whether a type button was pressed
  // since — see ProxyForm, which does the same.
  const [pxSniffed, setPxSniffed] = useState<string | null>(null);
  const pxKindTouched = useRef(false);
  const [pxTypedHost, setPxHost] = useState("");
  const [pxTypedPort, setPxPort] = useState("");
  /** A WireGuard proxy's .conf; see ProxyForm. */
  const [pxConf, setPxConf] = useState("");
  const pxWg = pxKind === "wireguard";
  const pxEndpoint = pxWg ? wgEndpoint(pxConf) : null;
  const pxHost = pxWg ? (pxEndpoint?.host ?? "") : pxTypedHost;
  const pxPort = pxWg ? String(pxEndpoint?.port ?? "") : pxTypedPort;
  const [pxUser, setPxUser] = useState("");
  const [pxPass, setPxPass] = useState("");
  const [pxRotate, setPxRotate] = useState("");
  const [pxChecker, setPxChecker] = useState("");
  const [pxCheck, setPxCheck] = useState<{
    ok: boolean; error?: string; ip?: string; country?: string;
    city?: string; timezone?: string; org?: string; ms?: number;
    udp_supported?: boolean;
    error_code?: string | null; error_detail?: string | null;
  } | null>(null);
  const [pxChecking, setPxChecking] = useState(false);
  const autoCheckedRef = useRef<Set<string>>(new Set());

  const [name, setName] = useState(editing?.name ?? "");
  const [tags, setTags] = useState((editing?.tags ?? []).join(", "));
  const [personaId, setPersonaId] = useState(editing?.persona_id ?? "");
  const chosenPersona = personas.find((p) => p.id === personaId);
  // Every other profile on this computer, for "this machine is taken".
  const [others, setOthers] = useState<Profile[]>([]);
  const usedBy = useMemo(() => {
    const m = new Map<string, string[]>();
    for (const r of others) m.set(r.persona_id, [...(m.get(r.persona_id) ?? []), r.name]);
    return m;
  }, [others]);
  const sharedWith = usedBy.get(personaId) ?? [];
  // The same pool a new profile is given from: this computer's OS, not taken.
  const unused = personas.filter((p) => !foreign(p) && !usedBy.has(p.id) && p.id !== personaId);
  const [proxyId, setProxyId] = useState(editing?.proxy?.id ?? "");
  /** Permission for THIS profile to open with none. Off unless it was already
   *  on: the refusal is the default and stays the default. */
  const [allowNoProxy, setAllowNoProxy] = useState(editing?.allow_no_proxy ?? false);
  const [confirmDirectOpen, setConfirmDirectOpen] = useState(false);
  // Empty means "follow the proxy's exit", which is what the agent resolves at
  // launch. Pre-filling Europe/Berlin made every profile ever created claim
  // Berlin — including the ones going out through São Paulo — and made the
  // follow-the-exit path unreachable, because the field was never empty.
  const [timezone, setTimezone] = useState(editing?.timezone ?? "");
  const [languages, setLanguages] = useState((editing?.languages ?? []).join(", "));
  const [customLangMode, setCustomLangMode] = useState((editing?.languages ?? []).length > 0);
  const [customUiMode, setCustomUiMode] = useState(Boolean(editing?.overrides?.ui_locale));
  const [customTzMode, setCustomTzMode] = useState(Boolean(editing?.timezone));
  const [customGeoMode, setCustomGeoMode] = useState(Boolean(editing?.overrides?.geolocation));
  // Machine fields pinned by hand. Each key absent means "as the persona has
  // it"; the whole is validated with the persona by the preview, the save and
  // the launch alike.
  const [overrides, setOverrides] = useState<MachineOverrides>(editing?.overrides ?? {});
  const setOv = (patch: Partial<MachineOverrides>) => setOverrides((o) => compact({ ...o, ...patch }));
  const setLaunch = (patch: Partial<NonNullable<MachineOverrides["launch"]>>) =>
    setOverrides((o) => {
      const merged = Object.fromEntries(
        Object.entries({ ...(o.launch ?? {}), ...patch }).filter(([, v]) => v !== undefined),
      ) as NonNullable<MachineOverrides["launch"]>;
      return compact({ ...o, launch: Object.keys(merged).length > 0 ? merged : undefined });
    });
  // Typed as text and parsed, so a half-typed "52.5" is not thrown away while
  // it is being written. Only a whole pair reaches the overrides.
  const [geoText, setGeoText] = useState(
    editing?.overrides?.geolocation
      ? `${editing.overrides.geolocation.latitude}, ${editing.overrides.geolocation.longitude}`
      : "",
  );
  const geoParsed = (() => {
    const m = /^\s*(-?\d+(?:\.\d+)?)\s*[,; ]\s*(-?\d+(?:\.\d+)?)\s*$/.exec(geoText);
    return m ? { latitude: Number(m[1]), longitude: Number(m[2]) } : null;
  })();
  const geoBad = geoText.trim() !== "" && geoParsed === null;
  useEffect(() => {
    setOv({ geolocation: geoParsed ?? undefined });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [geoText]);
  // A team profile's machine is fixed on the server; the picker is shown but
  // not live, rather than live and silently not saved.
  const machineLocked = editing?.origin === "team" || editing?.origin === "shared";
  // From the row. Both used to start empty and be saved empty: an edit that
  // touched only the name erased the notes and the start URLs.
  const [startUrls, setStartUrls] = useState((editing?.start_urls ?? []).join("\n"));
  const [notes, setNotes] = useState(editing?.notes ?? "");
  const [status, setStatus] = useState(editing?.status ?? "");
  // Domain lists the relay applies to this profile. Local profiles only — a
  // team profile's record lives on the server, which does not carry them.
  const [lists, setLists] = useState<DomainList[]>([]);
  const [blocklists, setBlocklists] = useState<string[]>(editing?.blocklists ?? []);

  useEffect(() => {
    // The other profiles on this computer, for which machines are taken
    // (issue #40): two profiles from one machine report the same screen, GPU,
    // cores and memory, and nothing on screen said so. A failed list costs the
    // marks, not the dialog.
    void Promise.all([api.personas(), api.profiles().catch(() => [] as Profile[])]).then(([p, rows]) => {
      setPersonas(p);
      setOthers(rows.filter((r) => r.id !== editing?.id));
      // A new profile gets a machine no other profile has, while one is left:
      // one machine per profile by default.
      const taken = new Set(rows.filter((r) => r.id !== editing?.id).map((r) => r.persona_id));
      const here = p.filter((x) => !foreign(x));
      const pool = here.length ? here : p;
      const fresh = pool.filter((x) => !taken.has(x.id));
      setPersonaId((current) => current || pickWeighted(fresh.length ? fresh : pool) || "");
    });
    void api.blocklists().then(setLists).catch(() => setLists([]));
    void api.kernelsList().then(setKernels).catch(() => setKernels([]));
    void api.subscriptionNodes(null).then(setSubNodes).catch(() => setSubNodes([]));
    if (!clientNet) {
      void api.clientNetworkGet().then(setActiveClientNet).catch(() => {});
    }
    if (editing && editing.origin === "local") {
      void api.profileGatewayBindingGet(editing.id).then((b) => {
        if (!b || b.mode === "legacy") return;
        setProxyMode("gateway");
        setGwMode(b.mode === "chain" ? "chain" : "direct_node");
        setGwPrimaryId(b.primary_node_id ?? "");
        if (b.landing_proxy_id) {
          setGwLandingKind("saved_proxy");
          setGwLandingProxyId(b.landing_proxy_id);
        } else {
          setGwLandingKind("sub_node");
          setGwLandingNodeId(b.landing_node_id ?? "");
        }
        setGwStrictUnique(b.strict_unique_ip ?? true);
        setGwAntiDrift(b.auto_trip_on_drift ?? true);
      }).catch(() => {});
    }
  }, []);

  // That world's proxies. A borrowed profile ("shared") keeps the old
  // behaviour, the shell's own list.
  useEffect(() => {
    void api.proxies(target === "shared" ? undefined : target).then(setProxies);
  }, [target]);

  // Recomputed on every change rather than on a "preview" button: a value you
  // have to ask for is a value nobody looks at.
  useEffect(() => {
    if (!personaId) return;
    let cancelled = false;
    void api
      .preview({
        persona_id: personaId,
        fp_seed: editing?.fp_seed ?? 0,
        is_new: !editing,
        // An empty field follows the exit, and the preview has to say what the
        // launch will claim rather than what the field contains. When the proxy
        // has been checked, that is its zone.
        timezone: timezone.trim() || pxCheck?.timezone || null,
        languages: languages.trim() ? splitList(languages) : null,
        overrides,
      })
      .then((p) => !cancelled && setPreview(p))
      .catch(() => !cancelled && setPreview(null));
    return () => {
      cancelled = true;
    };
  }, [personaId, timezone, languages, overrides, pxCheck?.timezone, editing?.fp_seed]);

  const checkSavedProxy = async (id: string) => {
    if (!id) return;
    setPxChecking(true);
    setPxCheck(null);
    try {
      const r = await api.checkProxy("", null, id, target === "shared" ? undefined : target);
      setPxCheck(r);
      if (r.ok) {
        void api.proxies(target === "shared" ? undefined : target).then(setProxies).catch(() => {});
      }
    } catch (e) {
      setPxCheck({ ok: false, error: say(e) });
    } finally {
      setPxChecking(false);
    }
  };

  const checkGatewayRoute = async () => {
    if (!gwPrimaryId) return;
    setPxChecking(true);
    setPxCheck(null);
    try {
      const r = await api.gatewayProbeBinding({
        profile_id: editing?.id ?? null,
        mode: gwMode,
        primary_node_id: gwPrimaryId,
        landing_node_id: gwMode === "chain" && gwLandingKind === "sub_node" ? (gwLandingNodeId || null) : null,
        landing_proxy_id: gwMode === "chain" && gwLandingKind === "saved_proxy" ? (gwLandingProxyId || null) : null,
        routing_policy: "strict_global",
        bypass_domains: [],
      });
      setPxCheck({
        ok: r.ok,
        error: r.error ?? undefined,
        ip: r.ip ?? undefined,
        country: r.country_code || r.country || undefined,
        city: r.city ?? undefined,
        timezone: r.timezone ?? undefined,
        org: r.org ?? undefined,
        ms: r.latency_ms ?? undefined,
        udp_supported: r.udp_supported,
      });
      if (r.ok) {
        void api.subscriptionNodes(null).then(setSubNodes).catch(() => {});
      }
    } catch (e) {
      setPxCheck({ ok: false, error: say(e) });
    } finally {
      setPxChecking(false);
    }
  };

  const checkDirectExit = async () => {
    setPxChecking(true);
    setPxCheck(null);
    try {
      const net = activeClientNet ?? (await api.clientNetworkGet());
      if (!activeClientNet) setActiveClientNet(net);
      const r = await probeEffectiveClientNetwork(net);
      setPxCheck({
        ok: r.ok,
        error: r.error ?? undefined,
        ip: r.ip ?? undefined,
        country: r.country_code || r.country || undefined,
        city: r.city ?? undefined,
        timezone: r.timezone ?? undefined,
        org: r.org ?? undefined,
        ms: r.latency_ms ?? undefined,
      });
    } catch (e) {
      setPxCheck({ ok: false, error: say(e) });
    } finally {
      setPxChecking(false);
    }
  };

  useEffect(() => {
    if (!autoCheckProxyIp || tab !== "Proxy" || proxyMode !== "saved" || !proxyId) return;
    if (autoCheckedRef.current.has(proxyId)) return;
    const item = proxies.find((x) => x.id === proxyId);
    if (!item || item.last_ip) return;
    autoCheckedRef.current.add(proxyId);
    void checkSavedProxy(proxyId);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [autoCheckProxyIp, tab, proxyMode, proxyId, proxies]);

  useEffect(() => {
    // `nearest` rather than `center`: it scrolls the list only when the card is
    // actually out of view, so opening the tab on an already-visible choice
    // does not jump.
    selectedCard.current?.scrollIntoView({ block: "nearest" });
  }, [personas.length, personaId, tab]);

  const problems = preview?.problems ?? [];

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      // A proxy typed inline is saved first, so the profile can point at it.
      const usingGateway = proxyMode === "gateway" && target === "local" && gwPrimaryId !== "";
      let useProxyId = proxyMode === "gateway" || proxyMode === "none" ? "" : proxyId;
      if (proxyMode === "configure" && pxComplete) {
        const saved = await api.saveProxy({
          id: "",
          name: `${pxHost.trim()}:${pxPort}`,
          kind: pxKind,
          host: pxHost.trim(),
          port: Number(pxPort),
          username: pxWg ? null : (pxUser || null),
          password: pxWg ? pxConf : (pxPass || null),
          last_country: pxCheck?.country ?? null,
          last_ip: pxCheck?.ip ?? null,
          rotate_url: pxWg ? null : (pxRotate.trim() || null),
          checker_url: pxChecker.trim() || null,
        }, target === "shared" ? undefined : target);
        useProxyId = saved.id;
      }

      if (usingGateway && gwMode === "chain" && !(gwLandingKind === "saved_proxy" ? gwLandingProxyId : gwLandingNodeId)) {
        throw new Error(pt("dlg.gwNeedLanding"));
      }

      const effectiveAllowNoProxy = !usingGateway && !useProxyId && allowNoProxy;

      const savedProfile = await api.saveProfile({
        id: editing?.id ?? "",
        // An existing profile keeps where it is filed; only a new one takes
        // the project currently being viewed. Editing a profile from the flat
        // list would otherwise move it out of its project.
        project_id: fileIn,
        name: name.trim() || "Untitled",
        notes,
        status: status.trim(),
        tags: splitList(tags),
        persona_id: personaId,
        // Zero means "assign one": the seed is generated once, on creation, and
        // never moves afterwards. Changing it would give a warmed account a
        // different fingerprint, which is the one thing it must never do.
        fp_seed: editing?.fp_seed ?? 0,
        // The id, not a copy of the proxy. Sending `{proxy: {id}}` was refused
        // with `missing field \`name\`` — serde wants the whole struct and
        // upsert_profile reads nothing from it but the id — so saving a profile
        // with a proxy from this dialog had never worked, and the error named a
        // field the person had already filled in on another tab.
        proxy_id: useProxyId || null,
        timezone: timezone.trim() || null,
        languages: languages.trim() ? splitList(languages) : null,
        overrides,
        kernel_id: kernelId || null,
        start_urls: splitList(startUrls, "\n"),
        // Only ever true for a profile that has no proxy. Leaving a stale
        // permission on a profile that was later given one would be a switch
        // nobody can see, waiting for the day the proxy is removed again.
        allow_no_proxy: effectiveAllowNoProxy,
        blocklists,
        last_opened_at: null,
      },
      // Where to save it. An existing profile goes back where it came from --
      // with both worlds in one list, the shell's mode no longer says which.
      // A new one goes where the dialog says, never to the shell's default.
      editing?.origin ?? where);

      const profileId = savedProfile.id || editing?.id || "";
      if (target === "local" && profileId) {
        if (usingGateway) {
          const primaryNode = subNodes.find((n) => n.id === gwPrimaryId);
          const landingNode = gwMode === "chain" && gwLandingKind === "sub_node"
            ? subNodes.find((n) => n.id === gwLandingNodeId)
            : undefined;
          const landingProxy = gwMode === "chain" && gwLandingKind === "saved_proxy"
            ? proxies.find((p) => p.id === gwLandingProxyId)
            : undefined;
          const expectedIp = gwMode === "chain"
            ? (landingNode?.exit_ip ?? landingProxy?.last_ip ?? (pxCheck?.ok ? pxCheck.ip ?? null : null))
            : (primaryNode?.exit_ip ?? (pxCheck?.ok ? pxCheck.ip ?? null : null));
          const expectedCountry = gwMode === "chain"
            ? (landingNode?.country_code ?? landingProxy?.last_country ?? (pxCheck?.ok ? pxCheck.country ?? null : null))
            : (primaryNode?.country_code ?? (pxCheck?.ok ? pxCheck.country ?? null : null));
          await api.profileGatewayBindingSet({
            profile_id: profileId,
            mode: gwMode,
            primary_node_id: gwPrimaryId,
            landing_node_id: gwMode === "chain" && gwLandingKind === "sub_node" ? (gwLandingNodeId || null) : null,
            landing_proxy_id: gwMode === "chain" && gwLandingKind === "saved_proxy" ? (gwLandingProxyId || null) : null,
            routing_policy: "strict_global",
            bypass_domains: [],
            expected_ip: expectedIp,
            expected_country: expectedCountry,
            strict_unique_ip: gwStrictUnique,
            check_ip_change: gwAntiDrift,
            check_country_change: gwAntiDrift,
            auto_trip_on_drift: gwAntiDrift,
          });
        } else if (editing) {
          await api.profileGatewayBindingClear(profileId).catch(() => {});
        }
      }
      onSaved();
    } catch (e) {
      setError(say(e));
    } finally {
      setBusy(false);
    }
  };

  const pxComplete = pxHost.trim() !== "" && Number(pxPort) > 0;
  // A team profile goes out through a proxy, always: the server refuses one
  // without, because launching it would send a colleague's traffic from their
  // own address. Said here, under the fields, with the button off, rather than
  // as an error after Create -- which is where it was said until 21.09.2026,
  // in English, to somebody whose interface was in Russian.
  const needsProxy = target === "team";
  const hasProxy =
    proxyMode === "saved"
      ? proxyId !== ""
      : proxyMode === "gateway"
        ? gwPrimaryId !== "" && (gwMode === "direct_node" || (gwLandingKind === "saved_proxy" ? gwLandingProxyId !== "" : gwLandingNodeId !== ""))
        : pxComplete;

  // Offered in both proxy modes. It lived under "saved" with "none" picked,
  // and a profile with no proxy opens on "configure", so the one place an
  // operator would look showed the address fields and nothing else. A tester
  // searched for it there and reported it missing (08.10.2026).
  const noProxyChoice = (
    <div style={{ marginTop: "var(--s-2)" }}>
      <div className="proSwitchGroup">
        <SwitchRow
          title={t("pd.allowNoProxy")}
          description={allowNoProxy ? t("pd.allowNoProxyOn") : t("pd.proxyRequired")}
          checked={allowNoProxy}
          onChange={(next) => {
            if (next) {
              setConfirmDirectOpen(true);
            } else {
              setConfirmDirectOpen(false);
              setAllowNoProxy(false);
            }
          }}
        />
      </div>
      {confirmDirectOpen && !allowNoProxy && (
        <div className="proDirectConfirm" role="alert">
          <div className="proDirectConfirmTitle">{pt("dlg.directConfirmTitle")}</div>
          <div className="proDirectConfirmBody">{pt("dlg.directConfirmBody")}</div>
          <div className="proDirectConfirmActions">
            <button
              type="button"
              className="ghost"
              onClick={() => setConfirmDirectOpen(false)}
            >
              {pt("dlg.directConfirmCancel")}
            </button>
            <button
              type="button"
              className="primary"
              onClick={() => {
                setAllowNoProxy(true);
                setConfirmDirectOpen(false);
              }}
            >
              {pt("dlg.directConfirmAccept")}
            </button>
          </div>
        </div>
      )}
    </div>
  );

  const pxUrl = () => proxyUrl(pxKind, pxHost, pxPort, pxUser, pxWg ? pxConf : pxPass);

  const renderCheckCard = () => {
    if (!pxCheck) return null;
    return (
      <div className={`proCheckCard ${pxCheck.ok ? "ok" : "bad"}`}>
        {pxCheck.ok ? (
          <>
            <div className="proCheckCardHead">
              <span>
                {pxCheck.country ? <span className="flag">{flag(pxCheck.country)}</span> : null}{" "}
                <strong>{[pxCheck.country, pxCheck.city].filter(Boolean).join(" · ")}</strong>
                {pxCheck.ip && <> · <span className="mono">{pxCheck.ip}</span></>}
                {pxCheck.timezone && <span className="muted"> · {pxCheck.timezone}</span>}
              </span>
              <span className="row" style={{ gap: 6 }}>
                {pxCheck.udp_supported && <span className="proBadge ok">UDP</span>}
                {pxCheck.ms != null && <span className="proxyLatency">{pxCheck.ms} ms</span>}
              </span>
            </div>
            {pxCheck.org && (
              <div className="muted small" style={{ marginTop: 3 }}>
                {pxCheck.org}
              </div>
            )}
            {pxCheck.timezone && timezone && pxCheck.timezone !== timezone && (
              <div className="muted small" style={{ marginTop: 4 }}>
                {t("px.setTimezone", { tz: pxCheck.timezone })}{" "}
                <button
                  type="button"
                  className="linky"
                  style={{ fontSize: 12 }}
                  onClick={() => setTimezone(pxCheck.timezone!)}
                >
                  →
                </button>
              </div>
            )}
          </>
        ) : (
          <div>
            {pxCheck.error_code
              ? say({ code: `pxc.${pxCheck.error_code}`, message: pxCheck.error, vars: { why: pxCheck.error_detail ?? "" } })
              : (pxCheck.error || t("px.checkBad"))}
          </div>
        )}
      </div>
    );
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal" role="dialog" aria-modal="true">
        <div className="modalHead">
          <h2>{editing ? t("pd.edit") : t("pd.new")}</h2>
        </div>

        <div className="tabs" role="tablist">
          {TABS.map((tb) => (
            <button
              key={tb}
              className="tab"
              role="tab"
              aria-selected={tb === tab}
              onClick={() => setTab(tb)}
            >
              {t(TAB_KEYS[tb])}
            </button>
          ))}
        </div>

        <div className="modalBody">
          <div className={tab === "Device" ? "form fill" : "form"}>
            {tab === "General" && (
              <>
                {!editing && canChoose && (
                  <div className="field">
                    <label>{t("pd.where")}</label>
                    <div>
                      <div className="segmented">
                        <button
                          aria-pressed={where === "local"}
                          onClick={() => {
                            setWhere("local");
                            setProxyId("");
                          }}
                        >
                          {t("pd.whereLocal")}
                        </button>
                        <button
                          aria-pressed={where === "team"}
                          onClick={() => {
                            setWhere("team");
                            setProxyId("");
                          }}
                        >
                          {t("pd.whereTeam")}
                        </button>
                      </div>
                      <p className="hint">{where === "local" ? t("pd.whereLocalHint") : t("pd.whereTeamHint")}</p>
                    </div>
                  </div>
                )}
                {needsProject && (
                  <div className="field">
                    <label>{t("pd.project")}</label>
                    <div>
                      {teamProjects.length > 0 ? (
                        <Select value={pickedProject} onChange={(e) => setPickedProject(e.target.value)}>
                          <option value="" disabled>{t("pd.projectPick")}</option>
                          {teamProjects.map((p) => (
                            <option key={p.id} value={p.id}>{p.name}</option>
                          ))}
                        </Select>
                      ) : null}
                      <p className="hint">{teamProjects.length > 0 ? t("pd.projectHint") : t("pd.noTeamProjects")}</p>
                    </div>
                  </div>
                )}
                {target === "local" && localProjects && localProjects.length > 0 && (
                  <div className="field">
                    <label htmlFor="p-local-project">{pt("dlg.projectLocal")}</label>
                    <div>
                      <Select
                        id="p-local-project"
                        value={pickedLocalProject}
                        onChange={(e) => setPickedLocalProject(e.target.value)}
                      >
                        <option value="">{pt("dlg.projectNone")}</option>
                        {localProjects.map((p) => (
                          <option key={p.id} value={p.id}>{p.name}</option>
                        ))}
                      </Select>
                    </div>
                  </div>
                )}
                <div className="field">
                  <label htmlFor="p-kernel">{pt("dlg.kernel")}</label>
                  <div>
                    <Select
                      id="p-kernel"
                      value={kernelId}
                      onChange={(e) => setKernelId(e.target.value)}
                    >
                      <option value="">{pt("dlg.kernelDefault")}</option>
                      {kernels.map((k) => (
                        <option key={k.id} value={k.id}>
                          {k.name} · {k.installed ? pt("kern.installed") : pt("kern.missing")}
                        </option>
                      ))}
                    </Select>
                    <p className="hint">{pt("dlg.kernelHint")}</p>
                    {kernelId && kernels.some((k) => k.id === kernelId && !k.installed) && (
                      <p className="warn small">{pt("dlg.kernelNotInstalled")}</p>
                    )}
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-name">{t("pd.name")}</label>
                  <div>
                    <input
                      id="p-name"
                      value={name}
                      autoFocus
                      placeholder="Shop DE"
                      onChange={(e) => setName(e.target.value)}
                    />
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-status">{t("pd.status")}</label>
                  <div>
                    <SuggestInput
                      id="p-status"
                      value={status}
                      placeholder={t("pd.statusPlaceholder")}
                      onChange={setStatus}
                      suggestions={SUGGESTED.map((s) => ({ value: s, label: t(`status.${s}`) }))}
                    />
                    <p className="hint">{t("pd.statusHint")}</p>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-tags">{t("pd.tags")}</label>
                  <div>
                    <input
                      id="p-tags"
                      value={tags}
                      placeholder="de, marketplace"
                      onChange={(e) => setTags(e.target.value)}
                    />
                    <p className="hint">{t("pd.tagsHint")}</p>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-urls">{t("pd.startUrls")}</label>
                  <div>
                    <textarea
                      id="p-urls"
                      rows={3}
                      value={startUrls}
                      placeholder={"https://example.com\nhttps://another.example"}
                      onChange={(e) => setStartUrls(e.target.value)}
                    />
                    <p className="hint">{t("pd.startUrlsHint")}</p>
                  </div>
                </div>
                {lists.length > 0 && (
                  <div className="field">
                    <label>{t("pd.domainLists")}</label>
                    <div>
                      <div className="proSwitchGroup">
                        {lists.map((l) => (
                          <SwitchRow
                            key={l.name}
                            compact
                            title={l.name}
                            description={
                              l.local
                                ? t("pd.listLocal", { n: l.domains })
                                : l.allow_only
                                  ? t("pd.listAllowOnly", { n: l.domains })
                                  : t("pd.listBlocks", { n: l.domains })
                            }
                            checked={l.local || blocklists.includes(l.name)}
                            disabled={l.local}
                            onChange={(checked) =>
                              setBlocklists((cur) =>
                                checked ? [...cur, l.name] : cur.filter((n) => n !== l.name),
                              )
                            }
                          />
                        ))}
                      </div>
                      <p className="hint">{t("pd.domainListsHint")}</p>
                    </div>
                  </div>
                )}
                <div className="field">
                  <label htmlFor="p-notes">{t("pd.notes")}</label>
                  <div>
                    <textarea
                      id="p-notes"
                      rows={3}
                      value={notes}
                      onChange={(e) => setNotes(e.target.value)}
                    />
                  </div>
                </div>
              </>
            )}

            {tab === "Logins" && (
              <div className="field">
                <div />
                <div>
                  {editing?.id ? (
                    <Logins profileId={editing.id} />
                  ) : (
                    <p className="hint">{t("pd.loginsAfterSave")}</p>
                  )}
                </div>
              </div>
            )}

            {tab === "Extensions" &&
              (editing?.id ? (
                <ProfileExtensions profile={editing} />
              ) : (
                <div className="field">
                  <div />
                  <p className="hint">{t("pd.extAfterSave")}</p>
                </div>
              ))}

            {tab === "Proxy" && (
              <>
                <div className="field">
                  <label>{t("pd.proxy")}</label>
                  <div className="segmented">
                    <button
                      aria-pressed={proxyMode === "configure"}
                      onClick={() => { setProxyMode("configure"); setPxCheck(null); }}
                    >
                      {t("px.configure")}
                    </button>
                    <button
                      aria-pressed={proxyMode === "saved"}
                      onClick={() => { setProxyMode("saved"); setPxCheck(null); }}
                    >
                      {t("px.saved")}
                    </button>
                    {target === "local" && (
                      <button
                        aria-pressed={proxyMode === "gateway"}
                        onClick={() => { setProxyMode("gateway"); setPxCheck(null); }}
                      >
                        {pt("dlg.proxyGateway")}
                      </button>
                    )}
                    {!needsProxy && (
                      <button
                        aria-pressed={proxyMode === "none"}
                        onClick={() => {
                          setProxyMode("none");
                          setConfirmDirectOpen(false);
                          setPxCheck(null);
                        }}
                      >
                        {pt("dlg.proxyNone")}
                      </button>
                    )}
                  </div>
                </div>

                {proxyMode === "none" ? (
                  <div className="field">
                    <label>{pt("dlg.proxyNone")}</label>
                    <div>
                      <div className="row" style={{ gap: 8, flexWrap: "wrap", alignItems: "center", marginBottom: 8 }}>
                        <button
                          type="button"
                          disabled={busy || pxChecking}
                          onClick={() => void checkDirectExit()}
                        >
                          {pxChecking ? pt("dlg.checkingProxy") : pt("dlg.checkDirectBtn")}
                        </button>
                        <span className="proBadge">
                          {pt("dlg.clientNetCurrent")}：{(() => {
                            const base = pt(clientNetModeKey(activeClientNet?.network_mode));
                            if (
                              activeClientNet?.network_mode === "custom" &&
                              activeClientNet.custom_proxy_host &&
                              activeClientNet.custom_proxy_port
                            ) {
                              return `${base} (${activeClientNet.custom_proxy_kind}://${activeClientNet.custom_proxy_host}:${activeClientNet.custom_proxy_port})`;
                            }
                            if (activeClientNet?.network_mode === "builtin" && activeClientNet.builtin_node_id) {
                              const node = subNodes.find((n) => n.id === activeClientNet.builtin_node_id);
                              return `${base} (${node?.name ?? activeClientNet.builtin_node_id})`;
                            }
                            return base;
                          })()}
                        </span>
                      </div>
                      <p className="hint" style={{ marginTop: 0 }}>
                        {allowNoProxy ? pt("dlg.proxyNoneNotice") : pt("dlg.proxyNoneOffNotice")}
                      </p>
                      {!needsProxy && noProxyChoice}
                      {renderCheckCard()}
                    </div>
                  </div>
                ) : proxyMode === "saved" ? (
                  <div className="field">
                    <label htmlFor="p-proxy">{t("px.saved")}</label>
                    <div>
                      <div className="row" style={{ gap: 8 }}>
                        <div style={{ flex: 1, minWidth: 0 }}>
                          <Select
                            id="p-proxy"
                            value={proxyId}
                            onChange={(e) => { setProxyId(e.target.value); setPxCheck(null); }}
                            searchable
                            searchPlaceholder={t("px.searchSaved")}
                            emptySearchText={t("cmd.nothing")}
                          >
                            <option value="">{t("pd.proxyNone")}</option>
                            {proxies.map((p) => (
                              <option key={p.id} value={p.id}>
                                {countryPrefix(p.last_country)}{p.name} · {p.kind}://{p.host}:{p.port}
                              </option>
                            ))}
                          </Select>
                        </div>
                        <button
                          type="button"
                          style={{ whiteSpace: "nowrap" }}
                          disabled={busy || pxChecking || !proxyId}
                          onClick={() => void checkSavedProxy(proxyId)}
                        >
                          {pxChecking ? pt("dlg.checkingProxy") : pt("dlg.checkSavedBtn")}
                        </button>
                      </div>
                      {renderCheckCard()}
                      {!proxyId && !needsProxy && noProxyChoice}
                      {!proxyId && needsProxy && <p className="hint">{t("pd.proxyRequired")}</p>}
                    </div>
                  </div>
                ) : proxyMode === "gateway" ? (
                  <>
                    <div className="field">
                      <label>{pt("dlg.gwMode")}</label>
                      <div className="segmented">
                        <button
                          aria-pressed={gwMode === "direct_node"}
                          onClick={() => setGwMode("direct_node")}
                        >
                          {pt("dlg.gwModeDirect")}
                        </button>
                        <button
                          aria-pressed={gwMode === "chain"}
                          onClick={() => setGwMode("chain")}
                        >
                          {pt("dlg.gwModeChain")}
                        </button>
                      </div>
                    </div>

                    <div className="field">
                      <label htmlFor="gw-primary">{pt("dlg.gwPrimaryNode")}</label>
                      <div>
                        <Select
                          id="gw-primary"
                          value={gwPrimaryId}
                          onChange={(e) => setGwPrimaryId(e.target.value)}
                          searchable
                          searchPlaceholder={pt("sub.searchPlaceholder")}
                          emptySearchText={t("cmd.nothing")}
                        >
                          <option value="">{pt("dlg.gwSelectNode")}</option>
                          {subNodes.map((n) => (
                            <option key={n.id} value={n.id}>
                              {n.country_code ? `[${n.country_code}] ` : ""}
                              {n.name} · {n.protocol.toUpperCase()} ({n.server}:{n.port})
                              {n.latency_ms != null ? ` · ${n.latency_ms}ms` : ""}
                            </option>
                          ))}
                        </Select>
                      </div>
                    </div>

                    {gwMode === "chain" && (
                      <>
                        <div className="field">
                          <label>{pt("dlg.gwLandingKind")}</label>
                          <div className="segmented">
                            <button
                              aria-pressed={gwLandingKind === "sub_node"}
                              onClick={() => setGwLandingKind("sub_node")}
                            >
                              {pt("dlg.gwLandingSubNode")}
                            </button>
                            <button
                              aria-pressed={gwLandingKind === "saved_proxy"}
                              onClick={() => setGwLandingKind("saved_proxy")}
                            >
                              {pt("dlg.gwLandingSavedProxy")}
                            </button>
                          </div>
                        </div>

                        <div className="field">
                          <label>{pt("dlg.gwLandingSelect")}</label>
                          <div>
                            {gwLandingKind === "sub_node" ? (
                              <Select
                                value={gwLandingNodeId}
                                onChange={(e) => setGwLandingNodeId(e.target.value)}
                                searchable
                                searchPlaceholder={pt("sub.searchPlaceholder")}
                                emptySearchText={t("cmd.nothing")}
                              >
                                <option value="">{pt("dlg.gwLandingSelect")}</option>
                                {subNodes.map((n) => (
                                  <option key={n.id} value={n.id}>
                                    {n.country_code ? `[${n.country_code}] ` : ""}
                                    {n.name} · {n.server}:{n.port}
                                  </option>
                                ))}
                              </Select>
                            ) : (
                              <Select
                                value={gwLandingProxyId}
                                onChange={(e) => setGwLandingProxyId(e.target.value)}
                                searchable
                                searchPlaceholder={t("px.searchSaved")}
                                emptySearchText={t("cmd.nothing")}
                              >
                                <option value="">{pt("dlg.gwLandingSelect")}</option>
                                {proxies.map((p) => (
                                  <option key={p.id} value={p.id}>
                                    {countryPrefix(p.last_country)}
                                    {p.name} · {p.kind}://{p.host}:{p.port}
                                  </option>
                                ))}
                              </Select>
                            )}
                          </div>
                        </div>
                      </>
                    )}

                    <div className="field">
                      <label>{pt("dlg.gwRoutingPolicy")}</label>
                      <span>{pt("dlg.gwPolicyStrict")}</span>
                    </div>

                    <div className="proSwitchGroup" style={{ marginTop: 4 }}>
                      <SwitchRow
                        title={pt("dlg.gwStrictUnique")}
                        description={pt("dlg.gwStrictUniqueDesc")}
                        checked={gwStrictUnique}
                        onChange={setGwStrictUnique}
                      />
                      <SwitchRow
                        title={pt("dlg.gwAntiDrift")}
                        description={pt("dlg.gwAntiDriftDesc")}
                        checked={gwAntiDrift}
                        onChange={setGwAntiDrift}
                      />
                    </div>

                    <div className="field" style={{ marginTop: 8 }}>
                      <label>{pt("tbl.checkProxy")}</label>
                      <div>
                        <button
                          type="button"
                          disabled={
                            busy ||
                            pxChecking ||
                            !gwPrimaryId ||
                            (gwMode === "chain" &&
                              !(gwLandingKind === "saved_proxy" ? gwLandingProxyId : gwLandingNodeId))
                          }
                          onClick={() => void checkGatewayRoute()}
                        >
                          {pxChecking ? pt("dlg.checkingProxy") : pt("dlg.checkGatewayBtn")}
                        </button>
                        {renderCheckCard()}
                        {!gwPrimaryId && !needsProxy && noProxyChoice}
                      </div>
                    </div>
                  </>
                ) : (
                  <>
                    <div className="field">
                      <label>{t("px.type")}</label>
                      <div className="segmented">
                        {["socks5", "http", "https", "wireguard"].map((k) => (
                          <button key={k} aria-pressed={pxKind === k}
                            onClick={() => { setPxKind(k); pxKindTouched.current = true; setPxSniffed(null); }}>
                            {k}
                          </button>
                        ))}
                      </div>
                      {pxSniffed && <div className="hint">{t("px.kindSniffed", { kind: pxSniffed })}</div>}
                    </div>

                    <div className="field">
                      <label htmlFor={pxWg ? "px-conf" : "px-host"}>{pxWg ? t("px.wgConf") : t("px.address")}</label>
                      <div>
                        {pxWg && <WireGuardConf id="px-conf" value={pxConf} onChange={setPxConf} />}
                        <div className="row" style={pxWg ? { marginTop: "var(--s-2)" } : undefined}>
                          {!pxWg && <>
                          <input
                            id="px-host"
                            value={pxHost}
                            placeholder="exit.provider.net"
                            onChange={(e) => setPxHost(e.target.value)}
                            onPaste={spreadPastedProxy((p) => {
                              pxKindTouched.current = false;
                              setPxSniffed(null);
                              setPxHost(p.host);
                              if (p.port) setPxPort(p.port);
                              if (p.kind) setPxKind(p.kind);
                              if (p.username !== undefined) setPxUser(p.username);
                              if (p.password !== undefined) setPxPass(p.password);
                            }, (k) => {
                              if (pxKindTouched.current) return;
                              setPxKind(k);
                              setPxSniffed(k);
                            })}
                          />
                          <input
                            style={{ width: 92 }}
                            value={pxPort}
                            placeholder="1080"
                            inputMode="numeric"
                            onChange={(e) => setPxPort(e.target.value.replace(/\D/g, ""))}
                          />
                          </>}
                          <button
                            style={{ whiteSpace: "nowrap" }}
                            disabled={busy || !pxComplete}
                            onClick={async () => {
                              setBusy(true);
                              setPxCheck(null);
                              try {
                                // The inline fields, which carry a typed password — so the URL is
                                // complete and there is no stored proxy to open.
                                setPxCheck(await api.checkProxy(pxUrl(), pxChecker));
                              } finally {
                                setBusy(false);
                              }
                            }}
                          >
                            {busy ? t("px.checking") : t("px.checkButton")}
                          </button>
                        </div>
                        {needsProxy && !pxComplete && (
                          <p className="hint">{t("pd.proxyRequired")}</p>
                        )}
                        {!needsProxy && !pxComplete && noProxyChoice}
                        {renderCheckCard()}
                      </div>
                    </div>

                    {!pxWg && <div className="field">
                      <label htmlFor="px-user">{t("px.credentials")}</label>
                      <div className="row">
                        <input
                          id="px-user"
                          value={pxUser}
                          placeholder={t("px.user")}
                          autoComplete="off"
                          onChange={(e) => setPxUser(e.target.value)}
                        />
                        <input
                          value={pxPass}
                          placeholder={t("px.password")}
                          type="password"
                          autoComplete="off"
                          onChange={(e) => setPxPass(e.target.value)}
                        />
                      </div>
                    </div>}

                    {!pxWg && <div className="field">
                      <label htmlFor="px-rotate">{t("px.rotate")}</label>
                      <div>
                        <input
                          id="px-rotate"
                          value={pxRotate}
                          placeholder="https://provider.example/rotate?key=…"
                          autoComplete="off"
                          onChange={(e) => setPxRotate(e.target.value)}
                        />
                        <p className="hint">{t("px.rotateHint")}</p>
                      </div>
                    </div>}

                    <div className="field">
                      <label htmlFor="px-checker">{t("px.checker")}</label>
                      <div>
                        <input
                          id="px-checker"
                          value={pxChecker}
                          placeholder={t("px.checkerDefault")}
                          autoComplete="off"
                          onChange={(e) => setPxChecker(e.target.value)}
                        />
                        <p className="hint">{t("px.checkerHint")}</p>
                      </div>
                    </div>
                  </>
                )}
              </>
            )}

            {tab === "Device" && (
              <>
                <div className="field grow">
                  <label>{t("pd.machine")}</label>
                  <div className="personaList">
                    {/* Machines of one's own above the catalogue, under their
                        own heading: mixed in by share, a capture sank to the
                        bottom of fourteen others and a tester asked for a list
                        of his own (13.10.2026). */}
                    {[
                      { own: true, title: t("pd.ownMachines") },
                      { own: false, title: t("pd.catalogue") },
                    ].map((g) => {
                      // This computer's OS first; the rest keep their order.
                      const list = personas
                        .filter((p) => !!p.own === g.own)
                        .sort((x, y) => Number(foreign(x)) - Number(foreign(y)));
                      if (list.length === 0) return null;
                      return (
                        <div key={String(g.own)}>
                          {personas.some((p) => p.own) && (
                            <div className="muted small personaGroup">{g.title}</div>
                          )}
                          {list.map((p) => (
                            <button
                              key={p.id}
                              ref={p.id === personaId ? selectedCard : undefined}
                              className="personaCard"
                              aria-pressed={p.id === personaId}
                              disabled={machineLocked && p.id !== personaId}
                              onClick={() => {
                                // Another OS takes a different list of screens and
                                // GPUs; a pinned one from the old list would only be
                                // refused, so it goes with the machine it came from.
                                const was = personas.find((x) => x.id === personaId)?.os.split(" ")[0];
                                if (was && was !== p.os.split(" ")[0]) setOv({ gpu: undefined, screen: undefined });
                                setPersonaId(p.id);
                              }}
                            >
                              <div
                                className="name"
                                title={osOf(p) === "Android" ? undefined : t("pd.ovScreenBase", { size: p.screen })}
                              >
                                {p.os} · {p.screen}
                              </div>
                              <div className="muted small sub">
                                <span className="gpu">{p.gpu}</span>
                                <span className="share">
                                  {/* A machine of one's own has no share of anything:
                                      its weight is a placeholder, not a census. */}
                                  {p.own
                                    ? t("pd.captured")
                                    : t("pd.share", { pct: (p.weight * 100).toFixed(1) })}
                                  {p.source === "measured" ? ` · ${t("pd.measured")}` : ""}
                                  {foreign(p) && <span className="otherOs">{` · ${t("pd.otherOs")}`}</span>}
                                  {usedBy.has(p.id) && (
                                    <span className="inUse" title={usedBy.get(p.id)!.join(", ")}>
                                      {` · ${t("pd.inUse", { n: usedBy.get(p.id)!.length })}`}
                                    </span>
                                  )}
                                </span>
                              </div>
                            </button>
                          ))}
                        </div>
                      );
                    })}
                    <p className="hint">
                      {machineLocked ? t("pd.machineLockedTeam") : t("pd.machineHint")}
                    </p>
                  </div>
                </div>
                {editing && editing.origin !== "team" && (
                  <div className="field" style={{ marginTop: "var(--s-4)" }}>
                    <label>{t("pd.seed")}</label>
                    <div>
                      <p className="hint">{t("pd.seedHint")}</p>
                      {!reseedArmed ? (
                        <button className="ghost" disabled={busy || editing.running} title={editing.running ? t("row.closeFirst") : undefined}
                          onClick={() => setReseedArmed(true)}>
                          {t("pd.reseed")}
                        </button>
                      ) : (
                        <div className="verdict bad">
                          <div>{t("pd.reseedWarn")}</div>
                          <div className="row" style={{ marginTop: "var(--s-2)" }}>
                            <button className="danger" disabled={busy}
                              onClick={async () => {
                                setBusy(true);
                                setError(null);
                                try {
                                  const r = await api.reseedProfile(editing.id, editing.origin);
                                  setReseeded(r.fp_seed);
                                  setReseedArmed(false);
                                  // The preview reads the seed from `editing`; a
                                  // re-roll is a new noise stream, so re-fetch.
                                  editing.fp_seed = r.fp_seed;
                                } catch (e) {
                                  setError(say(e));
                                } finally {
                                  setBusy(false);
                                }
                              }}>
                              {t("pd.reseedConfirm")}
                            </button>
                            <button className="ghost" onClick={() => setReseedArmed(false)}>{t("ui.cancel")}</button>
                          </div>
                        </div>
                      )}
                      {reseeded !== null && <p className="hint">{t("pd.reseeded")}</p>}
                    </div>
                  </div>
                )}
              </>
            )}

            {tab === "Machine" && (
              <>
                <p className="hint" style={{ marginTop: 0 }}>{t("pd.msIntro")}</p>
                <div className="field">
                  <label htmlFor="p-lang">{t("pd.languages")}</label>
                  <div>
                    <div className="segmented" style={{ marginBottom: customLangMode ? 8 : 0 }}>
                      <button
                        aria-pressed={!customLangMode}
                        onClick={() => {
                          setCustomLangMode(false);
                          setLanguages("");
                        }}
                      >
                        {pt("dlg.roxyMatchIp")}
                      </button>
                      <button
                        aria-pressed={customLangMode}
                        onClick={() => {
                          setCustomLangMode(true);
                          if (!languages.trim()) setLanguages("en-US, en");
                        }}
                      >
                        {pt("dlg.roxyCustom")}
                      </button>
                    </div>
                    {customLangMode && (
                      <>
                        <input
                          id="p-lang"
                          value={languages}
                          placeholder={t("pd.followExit")}
                          onChange={(e) => setLanguages(e.target.value)}
                        />
                        <Select
                          value=""
                          style={{ marginTop: "var(--s-2)" }}
                          onChange={(e) => e.target.value && setLanguages(e.target.value)}
                        >
                          <option value="">{t("pd.langPresets")}</option>
                          {LANGUAGE_SETS.map((l) => (
                            <option key={l} value={l}>{languageName(l.split(",")[0], lang)} · {l}</option>
                          ))}
                        </Select>
                      </>
                    )}
                    <p className="hint">{t("pd.languagesHint")}</p>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-ui">{t("pd.uiLocale")}</label>
                  <div>
                    <div className="segmented" style={{ marginBottom: customUiMode ? 8 : 0 }}>
                      <button
                        aria-pressed={!customUiMode}
                        onClick={() => {
                          setCustomUiMode(false);
                          setOv({ ui_locale: undefined });
                        }}
                      >
                        {pt("dlg.roxyMatchIp")}
                      </button>
                      <button
                        aria-pressed={customUiMode}
                        onClick={() => setCustomUiMode(true)}
                      >
                        {pt("dlg.roxyCustom")}
                      </button>
                    </div>
                    {customUiMode && (
                      <Select
                        id="p-ui"
                        value={overrides.ui_locale ?? ""}
                        onChange={(e) => setOv({ ui_locale: e.target.value || undefined })}
                      >
                        <option value="">
                          {t("pd.asMachine", { v: preview && !overrides.ui_locale ? preview.ui_locale : "…" })}
                        </option>
                        {(preview?.options?.ui_locales ?? []).map((l) => (
                          <option key={l} value={l}>{languageName(l, lang)}</option>
                        ))}
                      </Select>
                    )}
                    <p className="hint">{t("pd.uiLocaleHint")}</p>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-tz">{t("pd.timezone")}</label>
                  <div>
                    <div className="segmented" style={{ marginBottom: customTzMode ? 8 : 0 }}>
                      <button
                        aria-pressed={!customTzMode}
                        onClick={() => {
                          setCustomTzMode(false);
                          setTimezone("");
                        }}
                      >
                        {pt("dlg.roxyMatchIp")}
                      </button>
                      <button
                        aria-pressed={customTzMode}
                        onClick={() => setCustomTzMode(true)}
                      >
                        {pt("dlg.roxyCustom")}
                      </button>
                    </div>
                    {customTzMode && (
                      <SuggestInput
                        id="p-tz"
                        value={timezone}
                        placeholder={t("pd.followExit")}
                        onChange={setTimezone}
                        suggestions={TIME_ZONES.map((z) => ({ value: z }))}
                      />
                    )}
                    <p className="hint">{t("pd.timezoneHint")}</p>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-geo">{t("pd.geo")}</label>
                  <div>
                    <div className="segmented" style={{ marginBottom: customGeoMode ? 8 : 0 }}>
                      <button
                        aria-pressed={!customGeoMode}
                        onClick={() => {
                          setCustomGeoMode(false);
                          setGeoText("");
                        }}
                      >
                        {pt("dlg.roxyMatchIp")}
                      </button>
                      <button
                        aria-pressed={customGeoMode}
                        onClick={() => setCustomGeoMode(true)}
                      >
                        {pt("dlg.roxyCustom")}
                      </button>
                    </div>
                    {customGeoMode && (
                      <input
                        id="p-geo"
                        value={geoText}
                        placeholder="34.0522, -118.2437"
                        aria-invalid={geoBad}
                        onChange={(e) => setGeoText(e.target.value)}
                      />
                    )}
                    <p className={geoBad ? "hint error" : "hint"}>{geoBad ? t("pd.geoBad") : t("pd.geoHint")}</p>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-screen">{t("pd.screen")}</label>
                  <div>
                    <div className="row">
                      <Select
                        id="p-screen"
                        value={overrides.screen ? `${overrides.screen.width}x${overrides.screen.height}` : ""}
                        onChange={(e) => {
                          if (!e.target.value) return setOv({ screen: undefined });
                          const [w, h] = e.target.value.split("x").map(Number);
                          setOv({
                            screen: {
                              width: w,
                              height: h,
                              device_pixel_ratio:
                                overrides.screen?.device_pixel_ratio ?? preview?.base?.device_pixel_ratio ?? 1,
                            },
                          });
                        }}
                      >
                        <option value="">{t("pd.asMonitor")}</option>
                        {(preview?.options?.screens ?? []).map(([w, h]) => (
                          <option key={`${w}x${h}`} value={`${w}x${h}`}>{w}×{h}</option>
                        ))}
                      </Select>
                      {overrides.screen && <Select
                        aria-label={t("pd.dpr")}
                        title={t("pd.dpr")}
                        value={overrides.screen?.device_pixel_ratio ?? preview?.base?.device_pixel_ratio ?? 1}
                        onChange={(e) => {
                          const dpr = Number(e.target.value);
                          const [w, h] = overrides.screen
                            ? [overrides.screen.width, overrides.screen.height]
                            : preview?.base?.screen ?? [0, 0];
                          setOv({ screen: { width: w, height: h, device_pixel_ratio: dpr } });
                        }}
                      >
                        {(preview?.options?.device_pixel_ratios ?? [1]).map((d) => (
                          <option key={d} value={d}>{Math.round(d * 100)}%</option>
                        ))}
                      </Select>}
                    </div>
                    <p className="hint">{t("pd.screenHint")}</p>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-cores">{t("pd.cores")}</label>
                  <div>
                    <Select
                      id="p-cores"
                      value={overrides.cores ?? ""}
                      onChange={(e) => setOv({ cores: e.target.value ? Number(e.target.value) : undefined })}
                    >
                      <option value="">{t("pd.asMachine", { v: preview?.base?.cores ?? "…" })}</option>
                      {(preview?.options?.cores ?? []).map((c) => <option key={c} value={c}>{c}</option>)}
                    </Select>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-mem">{t("pd.memory")}</label>
                  <div>
                    <Select
                      id="p-mem"
                      value={overrides.memory_gb ?? ""}
                      onChange={(e) => setOv({ memory_gb: e.target.value ? Number(e.target.value) : undefined })}
                    >
                      <option value="">{t("pd.asMachine", { v: preview?.base?.memory_gb ?? "…" })}</option>
                      {(preview?.options?.memory_gb ?? []).map((m) => <option key={m} value={m}>{m}</option>)}
                    </Select>
                    <p className="hint">{t("pd.memoryHint")}</p>
                  </div>
                </div>
                <div className="field">
                  <label htmlFor="p-gpu">{t("pd.gpu")}</label>
                  <div>
                    {preview?.host_chip && !overrides.gpu ? (
                      <>
                        <Select id="p-gpu" value="" disabled onChange={() => {}}>
                          <option value="">{preview.host_chip}</option>
                        </Select>
                        <p className="hint">{t("pd.gpuHostChip", { chip: preview.host_chip })}</p>
                      </>
                    ) : (
                      <>
                        <Select
                          id="p-gpu"
                          value={overrides.gpu ?? ""}
                          onChange={(e) => setOv({ gpu: e.target.value || undefined })}
                        >
                          <option value="">{t("pd.asMachine", { v: preview?.base ? gpuName(preview.base.gpu) : "…" })}</option>
                          {(preview?.options?.gpus ?? []).map((g) => (
                            <option key={g.id} value={g.id}>{gpuName(g.renderer)}</option>
                          ))}
                        </Select>
                        <p className="hint">{t("pd.gpuHint")}</p>
                      </>
                    )}
                  </div>
                </div>

                <div className="proSection" style={{ marginTop: "var(--s-2)" }}>
                  <div className="proSectionHead">
                    <span className="proSectionTitle">{pt("dlg.roxyFingerprintGroup")}</span>
                    {Object.keys(overrides).length > 0 && (
                      <button
                        type="button"
                        className="ghost"
                        style={{ padding: "3px 8px", fontSize: 12 }}
                        onClick={() => {
                          setOverrides({});
                          setGeoText("");
                          setCustomUiMode(false);
                          setCustomGeoMode(false);
                        }}
                      >
                        {t("pd.resetOverrides")}
                      </button>
                    )}
                  </div>

                  <div className="proFieldGrid3" style={{ marginBottom: 12 }}>
                    <div className="proFieldStack">
                      <span className="proFieldLabel">{t("pd.canvasMode")}</span>
                      <div className="segmented">
                        <button
                          disabled={machineLocked}
                          aria-pressed={(overrides.canvas ?? "noise") !== "real"}
                          onClick={() => setOv({ canvas: undefined })}
                        >
                          {pt("dlg.roxyFpNoise")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.canvas === "real"}
                          onClick={() => setOv({ canvas: "real" })}
                        >
                          {pt("dlg.roxyFpReal")}
                        </button>
                      </div>
                    </div>

                    <div className="proFieldStack">
                      <span className="proFieldLabel">{pt("dlg.roxyAudioMode")}</span>
                      <div className="segmented">
                        <button
                          disabled={machineLocked}
                          aria-pressed={(overrides.audio ?? "noise") !== "real"}
                          onClick={() => setOv({ audio: undefined })}
                        >
                          {pt("dlg.roxyFpNoise")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.audio === "real"}
                          onClick={() => setOv({ audio: "real" })}
                        >
                          {pt("dlg.roxyFpReal")}
                        </button>
                      </div>
                    </div>

                    <div className="proFieldStack">
                      <span className="proFieldLabel">{pt("dlg.roxyClientRectsMode")}</span>
                      <div className="segmented">
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.client_rects === "noise"}
                          onClick={() => setOv({ client_rects: "noise" })}
                        >
                          {pt("dlg.roxyFpNoise")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={(overrides.client_rects ?? "real") !== "noise"}
                          onClick={() => setOv({ client_rects: undefined })}
                        >
                          {pt("dlg.roxyFpReal")}
                        </button>
                      </div>
                    </div>
                  </div>

                  <div className="proFieldGrid2">
                    <div className="proFieldStack">
                      <span className="proFieldLabel">{pt("dlg.roxyWebRtc")}</span>
                      <div className="segmented">
                        <button
                          disabled={machineLocked}
                          aria-pressed={!overrides.webrtc}
                          onClick={() => setOv({ webrtc: undefined })}
                        >
                          {pt("dlg.roxyWebRtcReplace")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.webrtc === "default_public_interface_only"}
                          onClick={() => setOv({ webrtc: "default_public_interface_only" })}
                        >
                          {pt("dlg.roxyWebRtcPublicOnly")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.webrtc === "default"}
                          onClick={() => setOv({ webrtc: "default" })}
                        >
                          {pt("dlg.roxyWebRtcReal")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.webrtc === "disabled"}
                          onClick={() => setOv({ webrtc: "disabled" })}
                        >
                          {pt("dlg.roxyWebRtcDisable")}
                        </button>
                      </div>
                    </div>

                    {overrides.webrtc !== "disabled" && (
                      <div className="proFieldStack">
                        <label htmlFor="p-webrtc-ip">{pt("dlg.roxyWebRtcPublicIp")}</label>
                        <input
                          id="p-webrtc-ip"
                          value={overrides.webrtc_public_ip ?? ""}
                          disabled={machineLocked}
                          placeholder="198.51.100.10"
                          onChange={(e) =>
                            setOv({ webrtc_public_ip: e.target.value.trim() || undefined })
                          }
                        />
                      </div>
                    )}

                    <div className="proFieldStack">
                      <span className="proFieldLabel">{pt("dlg.roxyGeoPerm")}</span>
                      <div className="segmented">
                        <button
                          disabled={machineLocked}
                          aria-pressed={!overrides.geo_permission}
                          onClick={() => setOv({ geo_permission: undefined })}
                        >
                          {pt("dlg.roxyPermPrompt")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.geo_permission === "granted"}
                          onClick={() => setOv({ geo_permission: "granted" })}
                        >
                          {pt("dlg.roxyPermGranted")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.geo_permission === "denied"}
                          onClick={() => setOv({ geo_permission: "denied" })}
                        >
                          {pt("dlg.roxyPermDenied")}
                        </button>
                      </div>
                    </div>

                    <div className="proFieldStack">
                      <span className="proFieldLabel">{pt("dlg.roxyNotifPerm")}</span>
                      <div className="segmented">
                        <button
                          disabled={machineLocked}
                          aria-pressed={!overrides.notifications_permission}
                          onClick={() => setOv({ notifications_permission: undefined })}
                        >
                          {pt("dlg.roxyPermPrompt")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.notifications_permission === "granted"}
                          onClick={() => setOv({ notifications_permission: "granted" })}
                        >
                          {pt("dlg.roxyPermGranted")}
                        </button>
                        <button
                          disabled={machineLocked}
                          aria-pressed={overrides.notifications_permission === "denied"}
                          onClick={() => setOv({ notifications_permission: "denied" })}
                        >
                          {pt("dlg.roxyPermDenied")}
                        </button>
                      </div>
                    </div>

                    <div className="proFieldStack">
                      <label htmlFor="p-geo-acc">{pt("dlg.roxyGeoAccuracy")}</label>
                      <input
                        id="p-geo-acc"
                        type="number"
                        min={1}
                        max={500000}
                        disabled={machineLocked}
                        placeholder="20000"
                        value={overrides.geo_accuracy ?? ""}
                        onChange={(e) =>
                          setOv({
                            geo_accuracy: e.target.value === "" ? undefined : Number(e.target.value),
                          })
                        }
                      />
                    </div>

                    <div className="proFieldStack">
                      <label htmlFor="p-webgpu">{pt("dlg.roxyWebGpu")}</label>
                      <Select
                        id="p-webgpu"
                        value={overrides.webgpu ?? ""}
                        disabled={machineLocked}
                        onChange={(e) =>
                          setOv({
                            webgpu: (e.target.value || undefined) as MachineOverrides["webgpu"],
                          })
                        }
                      >
                        <option value="">{pt("dlg.roxyWebGpuMatch")}</option>
                        <option value="disabled">{pt("dlg.roxyWebGpuDisabled")}</option>
                      </Select>
                    </div>

                    <div className="proFieldStack">
                      <div className="row" style={{ justifyContent: "space-between" }}>
                        <span className="proFieldLabel">{pt("dlg.roxyMediaDevices")}</span>
                        {overrides.media_devices && (
                          <button
                            type="button"
                            className="ghost"
                            style={{ padding: "1px 6px", fontSize: 11.5 }}
                            disabled={machineLocked}
                            onClick={() => setOv({ media_devices: undefined })}
                          >
                            {pt("dlg.roxyMediaReset")}
                          </button>
                        )}
                      </div>
                      <div className="row" style={{ gap: 6 }}>
                        <input
                          type="number"
                          min={0}
                          max={16}
                          style={{ flex: 1 }}
                          disabled={machineLocked}
                          placeholder="Mic 1"
                          value={overrides.media_devices?.audio_inputs ?? ""}
                          onChange={(e) => {
                            if (e.target.value === "" && !overrides.media_devices) return;
                            const prev = overrides.media_devices ?? { audio_inputs: 1, audio_outputs: 1, video_inputs: 1 };
                            setOv({ media_devices: { ...prev, audio_inputs: Math.max(0, Number(e.target.value || 0)) } });
                          }}
                        />
                        <input
                          type="number"
                          min={0}
                          max={16}
                          style={{ flex: 1 }}
                          disabled={machineLocked}
                          placeholder="Out 1"
                          value={overrides.media_devices?.audio_outputs ?? ""}
                          onChange={(e) => {
                            if (e.target.value === "" && !overrides.media_devices) return;
                            const prev = overrides.media_devices ?? { audio_inputs: 1, audio_outputs: 1, video_inputs: 1 };
                            setOv({ media_devices: { ...prev, audio_outputs: Math.max(0, Number(e.target.value || 0)) } });
                          }}
                        />
                        <input
                          type="number"
                          min={0}
                          max={16}
                          style={{ flex: 1 }}
                          disabled={machineLocked}
                          placeholder="Cam 1"
                          value={overrides.media_devices?.video_inputs ?? ""}
                          onChange={(e) => {
                            if (e.target.value === "" && !overrides.media_devices) return;
                            const prev = overrides.media_devices ?? { audio_inputs: 1, audio_outputs: 1, video_inputs: 1 };
                            setOv({ media_devices: { ...prev, video_inputs: Math.max(0, Number(e.target.value || 0)) } });
                          }}
                        />
                      </div>
                    </div>

                    <div className="proFieldStack">
                      <span className="proFieldLabel">{pt("dlg.roxyBattery")}</span>
                      <div className="row" style={{ gap: 10 }}>
                        <label className="row" style={{ gap: 8, cursor: "pointer", flex: 1 }}>
                          <Switch
                            disabled={machineLocked}
                            checked={overrides.battery?.charging ?? true}
                            label={pt("dlg.roxyBatteryCharging")}
                            onChange={(checked) =>
                              setOv({
                                battery: {
                                  charging: checked,
                                  level: overrides.battery?.level ?? 1,
                                },
                              })
                            }
                          />
                          <span className="small">{pt("dlg.roxyBatteryCharging")}</span>
                        </label>
                        <input
                          type="number"
                          min={1}
                          max={100}
                          style={{ width: 82 }}
                          disabled={machineLocked}
                          placeholder="100%"
                          value={overrides.battery ? Math.round(overrides.battery.level * 100) : ""}
                          onChange={(e) => {
                            if (e.target.value === "") {
                              setOv({ battery: undefined });
                              return;
                            }
                            const pct = Math.max(0, Math.min(100, Number(e.target.value)));
                            setOv({
                              battery: {
                                charging: overrides.battery?.charging ?? true,
                                level: Number((pct / 100).toFixed(2)),
                              },
                            });
                          }}
                        />
                      </div>
                    </div>
                  </div>

                  <div className="proFieldStack" style={{ marginTop: 12 }}>
                    <label htmlFor="pd-fonts-hidden">{t("pd.fontsHidden")}</label>
                    <textarea
                      id="pd-fonts-hidden"
                      rows={2}
                      disabled={machineLocked}
                      value={(overrides.fonts_hidden ?? []).join("\n")}
                      onChange={(e) => setOv({ fonts_hidden: e.target.value ? e.target.value.split("\n") : undefined })}
                      onBlur={() => setOv({ fonts_hidden: overrides.fonts_hidden?.map((s) => s.trim()).filter(Boolean) })}
                    />
                    <p className="hint" style={{ marginTop: 0 }}>{t("pd.fontsHiddenHint")}</p>
                  </div>
                </div>
              </>
            )}

            {tab === "Advanced" && (
              <>

                <div className="proSection">
                  <div className="proSectionHead">
                    <span className="proSectionTitle">{pt("dlg.roxyNetSection")}</span>
                  </div>
                  <div className="proFieldGrid2">
                    <div className="proFieldStack">
                      <label htmlFor="pd-net-type">{t("pd.netType")}</label>
                      <select
                        id="pd-net-type"
                        disabled={machineLocked}
                        value={overrides.netinfo?.effectiveType ?? ""}
                        onChange={(e) => setOv({ netinfo: { ...overrides.netinfo,
                          effectiveType: (e.target.value || undefined) as NonNullable<MachineOverrides["netinfo"]>["effectiveType"] } })}
                      >
                        <option value="">{t("pd.netReal")}</option>
                        {["slow-2g", "2g", "3g", "4g"].map((v) => <option key={v} value={v}>{v}</option>)}
                      </select>
                    </div>
                    <div className="proFieldStack">
                      <label htmlFor="pd-net-save">{t("pd.netSave")}</label>
                      <select
                        id="pd-net-save"
                        disabled={machineLocked}
                        value={overrides.netinfo?.saveData === undefined ? "" : String(overrides.netinfo.saveData)}
                        onChange={(e) => setOv({ netinfo: { ...overrides.netinfo,
                          saveData: e.target.value === "" ? undefined : e.target.value === "true" } })}
                      >
                        <option value="">{t("pd.netReal")}</option>
                        <option value="false">false</option>
                        <option value="true">true</option>
                      </select>
                    </div>
                    {(["downlink", "rtt"] as const).map((key) => (
                      <div className="proFieldStack" key={key}>
                        <label htmlFor={`pd-net-${key}`}>{t(key === "rtt" ? "pd.netRtt" : "pd.netDownlink")}</label>
                        <input
                          id={`pd-net-${key}`}
                          type="number"
                          min="0"
                          max={key === "rtt" ? 3000 : 10}
                          step={key === "rtt" ? 50 : 0.05}
                          disabled={machineLocked}
                          placeholder={String(key === "rtt" ? 150 : 5.5)}
                          value={overrides.netinfo?.[key] ?? ""}
                          onChange={(e) => setOv({ netinfo: { ...overrides.netinfo,
                            [key]: e.target.value === "" ? undefined : Number(e.target.value) } })}
                        />
                      </div>
                    ))}
                  </div>
                  <p className="hint" style={{ marginTop: 8 }}>{t("pd.netHint")}</p>
                </div>

                <div className="proSection">
                  <div className="proSectionHead">
                    <span className="proSectionTitle">{pt("dlg.roxyLaunchGroup")}</span>
                  </div>

                  <div className="proFieldGrid2" style={{ marginBottom: 14 }}>
                    <div className="proFieldStack">
                      <label htmlFor="pd-win-mode">{pt("dlg.roxyWinMode")}</label>
                      <Select
                        id="pd-win-mode"
                        value={overrides.launch?.window_mode ?? "default"}
                        disabled={machineLocked}
                        onChange={(e) =>
                          setLaunch({
                            window_mode:
                              e.target.value === "default"
                                ? undefined
                                : (e.target.value as "maximized" | "custom"),
                          })
                        }
                      >
                        <option value="default">{pt("dlg.roxyWinDefault")}</option>
                        <option value="maximized">{pt("dlg.roxyWinMax")}</option>
                        <option value="custom">{pt("dlg.roxyWinCustom")}</option>
                      </Select>
                      {overrides.launch?.window_mode === "custom" && (
                        <div className="row" style={{ gap: 6, marginTop: 4 }}>
                          <input
                            type="number"
                            min={320}
                            max={7680}
                            style={{ flex: 1 }}
                            placeholder="1280"
                            disabled={machineLocked}
                            value={overrides.launch?.window_width ?? 1280}
                            onChange={(e) =>
                              setLaunch({ window_width: Number(e.target.value || 1280) })
                            }
                          />
                          <span>×</span>
                          <input
                            type="number"
                            min={240}
                            max={4320}
                            style={{ flex: 1 }}
                            placeholder="800"
                            disabled={machineLocked}
                            value={overrides.launch?.window_height ?? 800}
                            onChange={(e) =>
                              setLaunch({ window_height: Number(e.target.value || 800) })
                            }
                          />
                        </div>
                      )}
                    </div>

                    <div className="proFieldStack">
                      <label htmlFor="pd-win-pos">{pt("dlg.roxyWinPos")}</label>
                      <Select
                        id="pd-win-pos"
                        value={overrides.launch?.window_position ?? "default"}
                        disabled={machineLocked}
                        onChange={(e) =>
                          setLaunch({
                            window_position:
                              e.target.value === "default"
                                ? undefined
                                : (e.target.value as NonNullable<NonNullable<MachineOverrides["launch"]>["window_position"]>),
                          })
                        }
                      >
                        <option value="default">{pt("dlg.roxyPosDefault")}</option>
                        <option value="top_left">{pt("dlg.roxyPosTL")}</option>
                        <option value="top_right">{pt("dlg.roxyPosTR")}</option>
                        <option value="bottom_left">{pt("dlg.roxyPosBL")}</option>
                        <option value="bottom_right">{pt("dlg.roxyPosBR")}</option>
                        <option value="custom">{pt("dlg.roxyPosCustom")}</option>
                      </Select>
                      {overrides.launch?.window_position === "custom" && (
                        <div className="row" style={{ gap: 6, marginTop: 4 }}>
                          <input
                            type="number"
                            style={{ flex: 1 }}
                            placeholder="X"
                            disabled={machineLocked}
                            value={overrides.launch?.window_x ?? 0}
                            onChange={(e) => setLaunch({ window_x: Number(e.target.value || 0) })}
                          />
                          <input
                            type="number"
                            style={{ flex: 1 }}
                            placeholder="Y"
                            disabled={machineLocked}
                            value={overrides.launch?.window_y ?? 0}
                            onChange={(e) => setLaunch({ window_y: Number(e.target.value || 0) })}
                          />
                        </div>
                      )}
                    </div>
                  </div>

                  <div className="proFieldStack" style={{ marginBottom: 14 }}>
                    <span className="proFieldLabel">{pt("dlg.roxyLaunchSwitchesGroup")}</span>
                    <div className="proSwitchGrid2">
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyRestoreSession")}
                        description={pt("dlg.roxyRestoreSessionDesc")}
                        checked={overrides.launch?.restore_last_session ?? true}
                        onChange={(checked) =>
                          setLaunch({ restore_last_session: checked ? undefined : false })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyStopIp")}
                        description={pt("dlg.roxyStopIpDesc")}
                        checked={overrides.launch?.stop_on_ip_change ?? true}
                        onChange={(checked) =>
                          setLaunch({ stop_on_ip_change: checked ? undefined : false })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyStopCountry")}
                        description={pt("dlg.roxyStopCountryDesc")}
                        checked={overrides.launch?.stop_on_country_change ?? true}
                        onChange={(checked) =>
                          setLaunch({ stop_on_country_change: checked ? undefined : false })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyDelCache")}
                        description={pt("dlg.roxyDelCacheDesc")}
                        checked={overrides.launch?.delete_cache_before_launch ?? false}
                        onChange={(checked) =>
                          setLaunch({ delete_cache_before_launch: checked || undefined })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyDelCookies")}
                        description={pt("dlg.roxyDelCookiesDesc")}
                        checked={overrides.launch?.delete_cookies_before_launch ?? false}
                        onChange={(checked) =>
                          setLaunch({ delete_cookies_before_launch: checked || undefined })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyDisableImg")}
                        description={pt("dlg.roxyDisableImgDesc")}
                        checked={overrides.launch?.disable_images ?? false}
                        onChange={(checked) =>
                          setLaunch({ disable_images: checked || undefined })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyMute")}
                        description={pt("dlg.roxyMuteDesc")}
                        checked={overrides.launch?.mute_audio ?? false}
                        onChange={(checked) =>
                          setLaunch({ mute_audio: checked || undefined })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyDnt")}
                        description={pt("dlg.roxyDntDesc")}
                        checked={overrides.launch?.do_not_track ?? false}
                        onChange={(checked) =>
                          setLaunch({ do_not_track: checked || undefined })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyNoSavePwd")}
                        description={pt("dlg.roxyNoSavePwdDesc")}
                        checked={overrides.launch?.disable_save_password ?? false}
                        onChange={(checked) =>
                          setLaunch({ disable_save_password: checked || undefined })
                        }
                      />
                      <SwitchRow
                        compact
                        disabled={machineLocked}
                        title={pt("dlg.roxyHeadless")}
                        description={pt("dlg.roxyHeadlessDesc")}
                        checked={overrides.launch?.headless ?? false}
                        onChange={(checked) =>
                          setLaunch({ headless: checked || undefined })
                        }
                      />
                    </div>
                  </div>

                  <div className="proFieldStack">
                    <label htmlFor="pd-extra-args">{pt("dlg.roxyExtraArgs")}</label>
                    <textarea
                      id="pd-extra-args"
                      rows={2}
                      disabled={machineLocked}
                      placeholder="--force-dark-mode"
                      value={(overrides.launch?.extra_args ?? []).join("\n")}
                      onChange={(e) =>
                        setLaunch({
                          extra_args: e.target.value
                            ? e.target.value.split("\n")
                            : undefined,
                        })
                      }
                      onBlur={() =>
                        setLaunch({
                          extra_args: overrides.launch?.extra_args
                            ?.map((s) => s.trim())
                            .filter(Boolean),
                        })
                      }
                    />
                  </div>
                </div>
              </>
            )}
          </div>

          <aside className="overview">
            <div className="row" style={{ justifyContent: "space-between", alignItems: "center", marginBottom: "var(--s-3)" }}>
              <h3 style={{ margin: 0 }}>{t("pd.overview")}</h3>
              {!machineLocked && personas.length > 1 && (
                <button
                  type="button"
                  className="ghost"
                  style={{ padding: "3px 8px", fontSize: 11.5 }}
                  onClick={() => {
                    const pool = personas.filter((p) => !foreign(p) && p.id !== personaId);
                    const picked = pickWeighted(pool.length ? pool : personas.filter((p) => p.id !== personaId));
                    if (!picked) return;
                    const was = chosenPersona ? osOf(chosenPersona) : undefined;
                    const next = personas.find((x) => x.id === picked);
                    if (was && next && was !== osOf(next)) setOv({ gpu: undefined, screen: undefined });
                    setPersonaId(picked);
                  }}
                >
                  {pt("dlg.randomFp")}
                </button>
              )}
            </div>
            <dl className="kv" style={{ marginBottom: "var(--s-3)" }}>
              <dt>{pt("dlg.ovProxySection")}</dt>
              <dd className="small">
                {proxyMode === "none" ? (
                  allowNoProxy ? pt("dlg.proxyNone") : pt("tbl.noProxyBadge")
                ) : proxyMode === "gateway" && gwPrimaryId ? (
                  <>
                    <span className="proBadge accent" style={{ marginRight: 6 }}>
                      {gwMode === "chain" ? pt("tbl.gwChainPrefix") : pt("tbl.gwPrefix")}
                    </span>
                    {subNodes.find((n) => n.id === gwPrimaryId)?.name ?? gwPrimaryId}
                  </>
                ) : proxyMode === "saved" && proxyId ? (
                  proxies.find((p) => p.id === proxyId)?.name ?? proxyId
                ) : proxyMode === "configure" && pxComplete ? (
                  `${pxKind}://${pxHost}:${pxPort}`
                ) : allowNoProxy ? (
                  pt("tbl.directBadge")
                ) : (
                  pt("tbl.noProxyBadge")
                )}
                {pxCheck?.ok && pxCheck.ip && (
                  <div className="muted mono small" style={{ marginTop: 2 }}>
                    {pxCheck.country ? `${flag(pxCheck.country)} ${pxCheck.country} · ` : ""}
                    {pxCheck.ip}
                    {pxCheck.ms != null ? ` · ${pxCheck.ms}ms` : ""}
                  </div>
                )}
              </dd>
            </dl>
            {/* Here rather than under the machine list: the list scrolls and this
                column is beside every tab, so the warning cannot scroll away. */}
            {chosenPersona && foreign(chosenPersona) && (
              <div className="verdict bad" style={{ marginBottom: "var(--s-3)" }}>
                {t("pd.osMismatch", { host: HOST_OS ?? "", os: osOf(chosenPersona) })}
              </div>
            )}
            {/* A fact, not a warning: a catalogue machine is a model many real
                computers share, and the profiles that use it still differ in
                canvas and audio seed and proxy. What links accounts is a shared
                exit, cookies or an ad account. The amber box read as a defect
                to a tester with five profiles on one MacBook model (22.11.2026). */}
            {chosenPersona && sharedWith.length > 0 && (
              <div className="muted small" style={{ marginBottom: "var(--s-3)" }}>
                {t("pd.machineShared", { names: sharedWith.join(", ") })}
                {!machineLocked && unused.length > 0 && (
                  <div style={{ marginTop: "var(--s-2)" }}>
                    <button
                      className="ghost"
                      onClick={() => {
                        const id = pickWeighted(unused);
                        if (!id) return;
                        const was = chosenPersona ? osOf(chosenPersona) : undefined;
                        const next = personas.find((x) => x.id === id);
                        if (was && next && was !== osOf(next)) setOv({ gpu: undefined, screen: undefined });
                        setPersonaId(id);
                      }}
                    >
                      {t("pd.pickUnused")}
                    </button>
                  </div>
                )}
              </div>
            )}
            {chosenPersona && (
              <dl className="kv" style={{ marginBottom: "var(--s-2)" }}>
                <dt>{t("pd.ovMachine")}</dt>
                <dd className="small">
                  {chosenPersona.os} · {chosenPersona.screen} · {chosenPersona.gpu}
                  <div className="muted mono small">{chosenPersona.id}</div>
                </dd>
              </dl>
            )}
            {preview ? (
              <>
                <dl className="kv">
                  <dt>{t("pd.ovPlatform")}</dt>
                  <dd>{preview.platform}</dd>
                  <dt>{t("pd.ovUserAgent")}</dt>
                  <dd className="mono small">{preview.user_agent}</dd>
                  <dt>{t("pd.ovChrome")}</dt>
                  <dd>{preview.chrome_version}</dd>
                  <dt>{t("pd.ovClientHints")}</dt>
                  <dd className="small">{preview.client_hints}</dd>
                  <dt>{t("pd.ovScreen")}</dt>
                  <dd>
                    {preview.screen ?? t("pd.ovScreenMonitor")}
                    <span className="muted small">
                      {" "}{preview.screen
                        ? t("pd.ovScreenDetail", { avail: preview.avail ?? "", dpr: preview.device_pixel_ratio ?? "", depth: preview.color_depth })
                        : t("pd.ovScreenDepth", { depth: preview.color_depth })}
                    </span>
                    {/* The machine above is named with a screen of its own, and
                        nothing said that sites do not see it (issues #45, #47). */}
                    {!preview.screen && preview.base && (
                      <div className="muted small">
                        {t("pd.ovScreenBase", { size: `${preview.base.screen[0]}×${preview.base.screen[1]}` })}
                      </div>
                    )}
                  </dd>
                  <dt>{t("pd.ovGpu")}</dt>
                  <dd className="small">
                    {preview.gpu_renderer}
                    <div className="muted">{preview.gpu_vendor} · {t("pd.ovWebglExt", { n: preview.webgl_extensions })}</div>
                  </dd>
                  <dt>{t("pd.ovWebgpu")}</dt>
                  <dd>{preview.webgpu ?? t("pd.ovFollowsHost")}</dd>
                  <dt>{t("pd.ovCpuRam")}</dt>
                  <dd>
                    {t("pd.ovCores", { n: preview.hardware_concurrency, gb: preview.device_memory })}
                    {preview.js_heap_gb !== null && (
                      <span className="muted small"> · {t("pd.ovHeap", { gb: preview.js_heap_gb })}</span>
                    )}
                  </dd>
                  <dt>{t("pd.ovTouch")}</dt>
                  <dd>{preview.max_touch_points}</dd>
                  <dt>{t("pd.ovTimezone")}</dt>
                  <dd>
                    {timezone.trim()
                      ? preview.timezone
                      : t("pd.ovFollowsExit", {
                          tz: pxCheck?.timezone
                            ?? proxies.find((x) => x.id === proxyId)?.last_timezone
                            ?? editing?.proxy?.last_timezone
                            ?? "?",
                        })}
                  </dd>
                  <dt>{t("pd.ovLanguages")}</dt>
                  <dd>
                    {preview.languages.join(", ")}
                    <span className="muted small"> · {t("pd.ovUiLocale", { l: preview.ui_locale })}</span>
                  </dd>
                  <dt>{t("pd.ovFonts")}</dt>
                  <dd>{preview.fonts}</dd>
                  <dt>{t("pd.ovAudio")}</dt>
                  <dd>{t("pd.ovAudioRate", { hz: preview.audio_sample_rate })}</dd>
                  <dt>{t("pd.ovVoices")}</dt>
                  <dd>{preview.voices ?? t("pd.ovFollowsHost")}</dd>
                  <dt>{t("pd.ovMedia")}</dt>
                  <dd>{preview.media_devices ?? t("pd.ovFollowsHost")}</dd>
                  <dt>{t("pd.ovWebrtc")}</dt>
                  <dd className="small">{preview.webrtc}</dd>
                  <dt>{t("pd.ovGeo")}</dt>
                  <dd className="small">
                    {preview.geolocation
                      ? t("pd.ovGeoPinned", { lat: preview.geolocation.latitude, lng: preview.geolocation.longitude })
                      : t("pd.ovGeoFollows")}
                  </dd>
                  <dt>{t("pd.ovSource")}</dt>
                  <dd className="small">
                    {preview.persona_source === "measured" ? t("pd.measured") : t("pd.derived")}
                    {" · "}{t("pd.ovWeight", { pct: (preview.persona_weight * 100).toFixed(1) })}
                  </dd>
                  <dt>{t("pd.ovNoise")}</dt>
                  <dd>
                    {[
                      preview.noise.canvas && t("pd.noiseCanvas"),
                      preview.noise.audio && t("pd.noiseAudio"),
                      preview.noise.client_rects && t("pd.noiseGeometry"),
                    ]
                      .filter(Boolean)
                      .join(", ") || t("pd.noiseNone")}
                  </dd>
                </dl>

                <div style={{ marginTop: "var(--s-4)" }}>
                  {problems.length === 0 ? (
                    <div className="verdict good">
                      {t("pd.consistent")}
                    </div>
                  ) : (
                    <div className="verdict bad">
                      {problems.map((p) => (
                        <div key={p}>{p}</div>
                      ))}
                    </div>
                  )}
                </div>
              </>
            ) : (
              <p className="muted small">{t("pd.pickMachine")}</p>
            )}
          </aside>
        </div>

        <div className="modalFoot">
          {error && <span className="error">{error}</span>}
          {!error && needsProject && !pickedProject && <span className="hint">{t("pd.needProject")}</span>}
          <div className="spacer" />
          <button className="ghost" onClick={onClose}>
            {t("ui.cancel")}
          </button>
          <button
            className="primary"
            disabled={busy || !personaId || problems.length > 0 || geoBad || (needsProxy && !hasProxy) || (needsProject && !pickedProject)}
            onClick={save}
          >
            {busy ? t("ui.saving") : editing ? t("ui.save") : t("ui.create")}
          </button>
        </div>
      </div>
    </div>
  );
}

function splitList(raw: string, sep = ","): string[] {
  return raw
    .split(sep)
    .map((s) => s.trim())
    .filter(Boolean);
}
