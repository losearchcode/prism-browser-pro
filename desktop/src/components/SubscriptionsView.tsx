// SPDX-License-Identifier: AGPL-3.0-or-later

import { useEffect, useMemo, useState } from "react";
import {
  api,
  type GatewayStatus,
  type SubscriptionNodeRow,
  type SubscriptionRow,
} from "../api";
import { useI18n } from "../i18n";
import { useProI18n } from "../i18nPro";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { Switch } from "./Switch";

function readBoolPref(key: string, fallback: boolean): boolean {
  try {
    const raw = window.localStorage.getItem(key);
    if (raw === "1" || raw === "true") return true;
    if (raw === "0" || raw === "false") return false;
  } catch {
    // Ignore storage unavailability
  }
  return fallback;
}

function writeBoolPref(key: string, value: boolean): void {
  try {
    window.localStorage.setItem(key, value ? "1" : "0");
  } catch {
    // Ignore storage unavailability
  }
}

type NodeStatusKind = "healthy" | "failed" | "untested";

function classifyNodeStatus(n: SubscriptionNodeRow): NodeStatusKind {
  if (n.status === "healthy" || (n.status === "active" && n.latency_ms != null)) {
    return "healthy";
  }
  if (n.status === "failed" || (n.last_checked_at != null && n.latency_ms == null)) {
    return "failed";
  }
  return "untested";
}

function fmtGb(bytes: number): string {
  if (!bytes || bytes <= 0) return "0 GB";
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
}

function fmtInterval(min: number): string | null {
  if (!min || min <= 0) return null;
  if (min % 60 === 0) return `${min / 60}h`;
  return `${min}m`;
}

function parseOutboundObject(raw: string): Record<string, unknown> {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // Fallback to empty object when raw string is somehow malformed.
  }
  return {};
}

function getStringField(obj: Record<string, unknown>, key: string): string {
  const v = obj[key];
  return typeof v === "string" ? v : "";
}

function getSniField(obj: Record<string, unknown>): string {
  const tls = obj.tls;
  if (tls && typeof tls === "object" && !Array.isArray(tls)) {
    const sni = (tls as Record<string, unknown>).server_name;
    if (typeof sni === "string") return sni;
  }
  return "";
}

function EditSubscriptionModal({
  sub,
  onSaved,
  onClose,
}: {
  sub: SubscriptionRow;
  onSaved: () => Promise<void>;
  onClose: () => void;
}) {
  const { say } = useI18n();
  const { pt } = useProI18n();

  const [name, setName] = useState(sub.name);
  const [url, setUrl] = useState(sub.url);
  const [format, setFormat] = useState(sub.format || "auto");
  const [autoMin, setAutoMin] = useState(String(sub.auto_update_minutes ?? 360));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async (andSync: boolean) => {
    const cleanUrl = url.trim();
    if (!cleanUrl) return;
    setSaving(true);
    setError(null);
    try {
      const cleanName = name.trim() || "未命名订阅";
      const parsedMin = Math.max(0, Number.parseInt(autoMin, 10) || 0);
      await api.subscriptionsUpsert(sub.id, cleanName, cleanUrl, format || "auto", parsedMin);
      if (andSync) {
        await api.subscriptionsSync(sub.id);
      }
      await onSaved();
      onClose();
    } catch (e) {
      setError(say(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && !saving && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" style={{ width: "min(640px, 94vw)" }}>
        <div className="modalHead" style={{ justifyContent: "space-between" }}>
          <h2 style={{ margin: 0 }}>{pt("sub.editSubTitle")}</h2>
          <button type="button" className="icon" disabled={saving} onClick={onClose} aria-label={pt("sub.cancel")}>
            <Icon name="close" size={14} />
          </button>
        </div>

        <div className="proModalScroll" style={{ padding: "16px 20px", display: "flex", flexDirection: "column", gap: 12, flex: 1 }}>
          <div className="proFieldStack">
            <label>{pt("sub.fieldSubName")}</label>
            <input value={name} onChange={(e) => setName(e.target.value)} disabled={saving} />
          </div>

          <div className="proFieldStack">
            <label>{pt("sub.fieldSubUrl")}</label>
            <textarea
              rows={3}
              spellCheck={false}
              style={{ fontFamily: "var(--mono)", fontSize: 12 }}
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              disabled={saving}
            />
          </div>

          <div className="proFieldGrid2">
            <div className="proFieldStack">
              <label>{pt("sub.fieldSubFormat")}</label>
              <Select value={format} onChange={(e) => setFormat(e.target.value)} disabled={saving}>
                <option value="auto">{pt("sub.formatAuto")}</option>
                <option value="clash">Clash YAML</option>
                <option value="singbox">Sing-box JSON</option>
                <option value="base64">Base64</option>
                <option value="uri-list">URI List</option>
              </Select>
            </div>
            <div className="proFieldStack">
              <label>{pt("sub.fieldSubAutoMin")}</label>
              <Select value={autoMin} onChange={(e) => setAutoMin(e.target.value)} disabled={saving}>
                <option value="0">{pt("sub.autoOff")}</option>
                <option value="60">{pt("sub.auto60")}</option>
                <option value="360">{pt("sub.auto360")}</option>
                <option value="720">{pt("sub.auto720")}</option>
                <option value="1440">{pt("sub.auto1440")}</option>
              </Select>
            </div>
          </div>

          {error && <div className="error">{error}</div>}
        </div>

        <div className="modalFoot" style={{ flexWrap: "wrap", gap: 8 }}>
          <button type="button" className="ghost" disabled={saving} onClick={onClose}>
            {pt("sub.cancel")}
          </button>
          <div className="spacer" />
          <button
            type="button"
            className="ghost"
            disabled={saving || !url.trim()}
            onClick={() => void save(false)}
          >
            {saving ? pt("sub.saving") : pt("sub.saveOnly")}
          </button>
          <button
            type="button"
            className="primary"
            disabled={saving || !url.trim()}
            onClick={() => void save(true)}
          >
            {saving ? pt("sub.syncing") : pt("sub.saveAndSync")}
          </button>
        </div>
      </div>
    </div>
  );
}

function EditNodeModal({
  node,
  onSaved,
  onClose,
}: {
  node: SubscriptionNodeRow;
  onSaved: () => Promise<void>;
  onClose: () => void;
}) {
  const { say } = useI18n();
  const { pt } = useProI18n();

  const initialObj = useMemo(() => parseOutboundObject(node.outbound_json), [node.outbound_json]);
  const [name, setName] = useState(node.name);
  const [server, setServer] = useState(node.server);
  const [port, setPort] = useState(String(node.port));
  const [username, setUsername] = useState(() => getStringField(initialObj, "username"));
  const [password, setPassword] = useState(() => getStringField(initialObj, "password"));
  const [uuidVal, setUuidVal] = useState(() => getStringField(initialObj, "uuid"));
  const [sni, setSni] = useState(() => getSniField(initialObj));
  const [rawUri, setRawUri] = useState("");
  const [showJson, setShowJson] = useState(false);
  const [rawJson, setRawJson] = useState(() => {
    try {
      return JSON.stringify(JSON.parse(node.outbound_json), null, 2);
    } catch {
      return node.outbound_json;
    }
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const hasAuthUser = "username" in initialObj || node.protocol === "socks" || node.protocol === "http";
  const hasPass =
    "password" in initialObj ||
    node.protocol === "socks" ||
    node.protocol === "http" ||
    node.protocol === "trojan" ||
    node.protocol === "hysteria2" ||
    node.protocol === "hy2" ||
    node.protocol === "tuic" ||
    node.protocol === "shadowsocks" ||
    node.protocol === "ss";
  const hasUuid = "uuid" in initialObj || node.protocol === "vless" || node.protocol === "vmess" || node.protocol === "tuic";
  const hasTls = "tls" in initialObj || sni !== "";

  const applyStructuredPatchToJson = (
    baseText: string,
    patch: {
      nextServer?: string;
      nextPort?: number;
      nextUser?: string;
      nextPass?: string;
      nextUuid?: string;
      nextSni?: string;
    },
  ): string | null => {
    try {
      const parsed: unknown = JSON.parse(baseText);
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
      const obj = parsed as Record<string, unknown>;
      if (patch.nextServer !== undefined) obj.server = patch.nextServer.trim();
      if (patch.nextPort !== undefined && patch.nextPort > 0) obj.server_port = patch.nextPort;
      if (patch.nextUser !== undefined && (hasAuthUser || "username" in obj)) {
        if (patch.nextUser) obj.username = patch.nextUser;
        else delete obj.username;
      }
      if (patch.nextPass !== undefined && (hasPass || "password" in obj)) {
        if (patch.nextPass) obj.password = patch.nextPass;
        else delete obj.password;
      }
      if (patch.nextUuid !== undefined && (hasUuid || "uuid" in obj)) {
        if (patch.nextUuid.trim()) obj.uuid = patch.nextUuid.trim();
      }
      if (patch.nextSni !== undefined && (hasTls || patch.nextSni.trim())) {
        const tls: Record<string, unknown> =
          obj.tls && typeof obj.tls === "object" && !Array.isArray(obj.tls)
            ? { ...(obj.tls as Record<string, unknown>) }
            : { enabled: true };
        if (patch.nextSni.trim()) tls.server_name = patch.nextSni.trim();
        else delete tls.server_name;
        obj.tls = tls;
      }
      return JSON.stringify(obj, null, 2);
    } catch {
      return null;
    }
  };

  const syncFromRawJson = (nextText: string) => {
    setRawJson(nextText);
    try {
      const parsed: unknown = JSON.parse(nextText);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        const obj = parsed as Record<string, unknown>;
        if (typeof obj.server === "string") setServer(obj.server);
        if (typeof obj.server_port === "number" && obj.server_port > 0) setPort(String(obj.server_port));
        if ("username" in obj || typeof obj.username === "string") setUsername(getStringField(obj, "username"));
        if ("password" in obj || typeof obj.password === "string") setPassword(getStringField(obj, "password"));
        if ("uuid" in obj || typeof obj.uuid === "string") setUuidVal(getStringField(obj, "uuid"));
        if ("tls" in obj) setSni(getSniField(obj));
      }
    } catch {
      // Allow mid-edit invalid JSON until save time.
    }
  };

  const save = async (andProbe: boolean) => {
    setError(null);
    const trimmedUri = rawUri.trim();
    if (trimmedUri) {
      setSaving(true);
      try {
        await api.subscriptionUpdateNode({
          id: node.id,
          name: name.trim() || undefined,
          raw_uri: trimmedUri,
        });
        if (andProbe) {
          await api.subscriptionProbeNodes([node.id]);
        }
        await onSaved();
        onClose();
      } catch (e) {
        setError(say(e));
      } finally {
        setSaving(false);
      }
      return;
    }

    const parsedPort = Number.parseInt(port, 10);
    if (!Number.isFinite(parsedPort) || parsedPort < 1 || parsedPort > 65535) {
      setError(pt("sub.invalidPort"));
      return;
    }

    let finalOutbound: string;
    try {
      const parsed: unknown = JSON.parse(rawJson);
      if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
        setError(pt("sub.invalidJson"));
        return;
      }
      finalOutbound = JSON.stringify(parsed);
    } catch {
      setError(pt("sub.invalidJson"));
      return;
    }

    setSaving(true);
    try {
      await api.subscriptionUpdateNode({
        id: node.id,
        name: name.trim() || node.name,
        server: server.trim() || node.server,
        port: parsedPort,
        outbound_json: finalOutbound,
      });
      if (andProbe) {
        await api.subscriptionProbeNodes([node.id]);
      }
      await onSaved();
      onClose();
    } catch (e) {
      setError(say(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && !saving && onClose()}>
      <div className="modal" role="dialog" aria-modal="true" style={{ width: "min(720px, 95vw)" }}>
        <div className="modalHead" style={{ justifyContent: "space-between" }}>
          <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
            <h2 style={{ margin: 0 }}>{pt("sub.editNodeTitle")}</h2>
            <span className="proBadge">{node.protocol.toUpperCase()}</span>
          </div>
          <button type="button" className="icon" disabled={saving} onClick={onClose} aria-label={pt("sub.cancel")}>
            <Icon name="close" size={14} />
          </button>
        </div>

        <div className="proModalScroll" style={{ padding: "16px 20px", display: "flex", flexDirection: "column", gap: 12, flex: 1 }}>
          {node.subscription_id && (
            <div className="notice warnBar" style={{ margin: 0 }}>
              {pt("sub.nodeFromSubHint")}
            </div>
          )}

          <div className="proFieldStack">
            <label>{pt("sub.fieldReplaceUri")}</label>
            <input
              value={rawUri}
              spellCheck={false}
              placeholder="socks5://user:pass@1.2.3.4:1080#备注名"
              onChange={(e) => setRawUri(e.target.value)}
              disabled={saving}
            />
            <span className="hint">{pt("sub.fieldReplaceUriHint")}</span>
          </div>

          <div className="proFieldStack">
            <label>{pt("sub.fieldNodeName")}</label>
            <input value={name} onChange={(e) => setName(e.target.value)} disabled={saving} />
          </div>

          <div className="proFieldGrid2" style={{ opacity: rawUri.trim() ? 0.5 : 1 }}>
            <div className="proFieldStack">
              <label>{pt("sub.fieldNodeServer")}</label>
              <input
                value={server}
                disabled={saving || !!rawUri.trim()}
                onChange={(e) => {
                  const val = e.target.value;
                  setServer(val);
                  const patched = applyStructuredPatchToJson(rawJson, { nextServer: val });
                  if (patched) setRawJson(patched);
                }}
              />
            </div>
            <div className="proFieldStack">
              <label>{pt("sub.fieldNodePort")}</label>
              <input
                type="number"
                min={1}
                max={65535}
                value={port}
                disabled={saving || !!rawUri.trim()}
                onChange={(e) => {
                  const val = e.target.value;
                  setPort(val);
                  const num = Number.parseInt(val, 10);
                  if (Number.isFinite(num) && num >= 1 && num <= 65535) {
                    const patched = applyStructuredPatchToJson(rawJson, { nextPort: num });
                    if (patched) setRawJson(patched);
                  }
                }}
              />
            </div>
          </div>

          {(hasAuthUser || hasPass || hasUuid || hasTls) && (
            <div className="proFieldGrid2" style={{ opacity: rawUri.trim() ? 0.5 : 1 }}>
              {hasAuthUser && (
                <div className="proFieldStack">
                  <label>{pt("sub.fieldNodeUser")}</label>
                  <input
                    value={username}
                    disabled={saving || !!rawUri.trim()}
                    onChange={(e) => {
                      const val = e.target.value;
                      setUsername(val);
                      const patched = applyStructuredPatchToJson(rawJson, { nextUser: val });
                      if (patched) setRawJson(patched);
                    }}
                  />
                </div>
              )}
              {hasPass && (
                <div className="proFieldStack">
                  <label>{pt("sub.fieldNodePass")}</label>
                  <input
                    value={password}
                    spellCheck={false}
                    disabled={saving || !!rawUri.trim()}
                    onChange={(e) => {
                      const val = e.target.value;
                      setPassword(val);
                      const patched = applyStructuredPatchToJson(rawJson, { nextPass: val });
                      if (patched) setRawJson(patched);
                    }}
                  />
                </div>
              )}
              {hasUuid && (
                <div className="proFieldStack">
                  <label>{pt("sub.fieldNodeUuid")}</label>
                  <input
                    value={uuidVal}
                    spellCheck={false}
                    disabled={saving || !!rawUri.trim()}
                    onChange={(e) => {
                      const val = e.target.value;
                      setUuidVal(val);
                      const patched = applyStructuredPatchToJson(rawJson, { nextUuid: val });
                      if (patched) setRawJson(patched);
                    }}
                  />
                </div>
              )}
              {hasTls && (
                <div className="proFieldStack">
                  <label>{pt("sub.fieldNodeSni")}</label>
                  <input
                    value={sni}
                    spellCheck={false}
                    disabled={saving || !!rawUri.trim()}
                    onChange={(e) => {
                      const val = e.target.value;
                      setSni(val);
                      const patched = applyStructuredPatchToJson(rawJson, { nextSni: val });
                      if (patched) setRawJson(patched);
                    }}
                  />
                </div>
              )}
            </div>
          )}

          <div>
            <button type="button" className="ghost" onClick={() => setShowJson((v) => !v)}>
              {showJson ? pt("sub.toggleJsonHide") : pt("sub.toggleJsonShow")}
            </button>
          </div>

          {showJson && (
            <div className="proFieldStack">
              <label>{pt("sub.fieldAdvancedJson")}</label>
              <textarea
                rows={9}
                spellCheck={false}
                style={{ fontFamily: "var(--mono)", fontSize: 12 }}
                value={rawJson}
                disabled={saving || !!rawUri.trim()}
                onChange={(e) => syncFromRawJson(e.target.value)}
              />
            </div>
          )}

          {error && <div className="error">{error}</div>}
        </div>

        <div className="modalFoot" style={{ flexWrap: "wrap", gap: 8 }}>
          <button type="button" className="ghost" disabled={saving} onClick={onClose}>
            {pt("sub.cancel")}
          </button>
          <div className="spacer" />
          <button type="button" className="ghost" disabled={saving} onClick={() => void save(false)}>
            {saving ? pt("sub.saving") : pt("sub.saveNode")}
          </button>
          <button type="button" className="primary" disabled={saving} onClick={() => void save(true)}>
            <Icon name="probe" size={14} /> {saving ? pt("sub.saving") : pt("sub.saveAndProbe")}
          </button>
        </div>
      </div>
    </div>
  );
}

export function SubscriptionsView({
  onGatewayStatus,
  onError,
}: {
  onGatewayStatus?: (st: GatewayStatus) => void;
  onError: (msg: string) => void;
}) {
  const { say } = useI18n();
  const { pt } = useProI18n();

  const [status, setStatus] = useState<GatewayStatus | null>(null);
  const [subs, setSubs] = useState<SubscriptionRow[]>([]);
  const [nodes, setNodes] = useState<SubscriptionNodeRow[]>([]);
  const [loading, setLoading] = useState(true);
  const [gwBusy, setGwBusy] = useState(false);
  const [syncingSub, setSyncingSub] = useState(false);
  const [importingUris, setImportingUris] = useState(false);
  const [probingBatch, setProbingBatch] = useState(false);
  const [refreshing, setRefreshing] = useState(false);

  const [subName, setSubName] = useState("");
  const [subUrl, setSubUrl] = useState("");
  const [uriText, setUriText] = useState("");
  const [filterSub, setFilterSub] = useState<string>("all");
  const [orphanOnly, setOrphanOnly] = useState(false);
  const [filterRegion, setFilterRegion] = useState<string>("all");
  const [filterStatus, setFilterStatus] = useState<"all" | NodeStatusKind>("all");
  const [filterProto, setFilterProto] = useState<string>("all");
  const [query, setQuery] = useState("");
  const [probingId, setProbingId] = useState<string | null>(null);
  const [showSetup, setShowSetup] = useState(() => readBoolPref("prism.subs.showSetup", true));
  const [showSubs, setShowSubs] = useState(() => readBoolPref("prism.subs.showSubs", true));
  const [editingSub, setEditingSub] = useState<SubscriptionRow | null>(null);
  const [editingNode, setEditingNode] = useState<SubscriptionNodeRow | null>(null);

  const toggleSetup = () => {
    setShowSetup((prev) => {
      const next = !prev;
      writeBoolPref("prism.subs.showSetup", next);
      return next;
    });
  };

  const toggleSubs = () => {
    setShowSubs((prev) => {
      const next = !prev;
      writeBoolPref("prism.subs.showSubs", next);
      return next;
    });
  };

  const loadAll = async () => {
    try {
      const [st, subList, nodeList] = await Promise.all([
        api.gatewayStatus(),
        api.subscriptionsList(),
        api.subscriptionNodes(null),
      ]);
      setStatus(st);
      onGatewayStatus?.(st);
      setSubs(subList);
      setNodes(nodeList);
    } catch (e) {
      onError(say(e));
    } finally {
      setLoading(false);
    }
  };

  const refreshAll = async () => {
    setRefreshing(true);
    try {
      await loadAll();
    } finally {
      setRefreshing(false);
    }
  };

  useEffect(() => {
    void loadAll();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const startGateway = async () => {
    setGwBusy(true);
    try {
      const st = await api.gatewayStart();
      setStatus(st);
      onGatewayStatus?.(st);
    } catch (e) {
      onError(say(e));
    } finally {
      setGwBusy(false);
    }
  };

  const stopGateway = async () => {
    setGwBusy(true);
    try {
      const st = await api.gatewayStop();
      setStatus(st);
      onGatewayStatus?.(st);
    } catch (e) {
      onError(say(e));
    } finally {
      setGwBusy(false);
    }
  };

  const addAndSync = async () => {
    const url = subUrl.trim();
    if (!url) return;
    setSyncingSub(true);
    try {
      const name = subName.trim() || "未命名订阅";
      const created = await api.subscriptionsUpsert(null, name, url, "auto", 360);
      await api.subscriptionsSync(created.id);
      setSubName("");
      setSubUrl("");
      await loadAll();
    } catch (e) {
      onError(say(e));
    } finally {
      setSyncingSub(false);
    }
  };

  const syncSub = async (id: string) => {
    setSyncingSub(true);
    try {
      await api.subscriptionsSync(id);
      await loadAll();
    } catch (e) {
      onError(say(e));
    } finally {
      setSyncingSub(false);
    }
  };

  const removeSub = async (id: string) => {
    if (!window.confirm(pt("sub.deleteSubConfirm"))) return;
    setSyncingSub(true);
    try {
      await api.subscriptionsDelete(id);
      if (filterSub === id) setFilterSub("all");
      await loadAll();
    } catch (e) {
      onError(say(e));
    } finally {
      setSyncingSub(false);
    }
  };

  const importUris = async () => {
    const raw = uriText.trim();
    if (!raw) return;
    setImportingUris(true);
    try {
      await api.subscriptionImportUris(raw);
      setUriText("");
      await loadAll();
    } catch (e) {
      onError(say(e));
    } finally {
      setImportingUris(false);
    }
  };

  const probeBatch = async (nodeIds: string[]) => {
    if (nodeIds.length === 0) return;
    setProbingBatch(true);
    try {
      await api.subscriptionProbeNodes(nodeIds);
      await loadAll();
    } catch (e) {
      onError(say(e));
    } finally {
      setProbingBatch(false);
    }
  };

  const probeOne = async (id: string) => {
    setProbingId(id);
    try {
      await api.subscriptionProbeNodes([id]);
      await loadAll();
    } catch (e) {
      onError(say(e));
    } finally {
      setProbingId(null);
    }
  };

  const deleteNode = async (id: string) => {
    try {
      await api.subscriptionDeleteNode(id);
      await loadAll();
    } catch (e) {
      onError(say(e));
    }
  };

  const manualCount = useMemo(
    () => nodes.filter((n) => !n.subscription_id).length,
    [nodes],
  );

  const subNodeCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const n of nodes) {
      if (n.subscription_id) {
        counts.set(n.subscription_id, (counts.get(n.subscription_id) ?? 0) + 1);
      }
    }
    return counts;
  }, [nodes]);

  const scopedSourceNodes = useMemo(
    () =>
      nodes.filter((n) => {
        if (filterSub === "manual" && n.subscription_id) return false;
        if (filterSub !== "all" && filterSub !== "manual" && n.subscription_id !== filterSub) {
          return false;
        }
        if (orphanOnly && !n.is_orphaned) return false;
        return true;
      }),
    [nodes, filterSub, orphanOnly],
  );

  const regionOptions = useMemo(() => {
    const counts = new Map<string, number>();
    let unknown = 0;
    for (const n of scopedSourceNodes) {
      const code = (n.country_code ?? "").trim().toUpperCase();
      if (code) counts.set(code, (counts.get(code) ?? 0) + 1);
      else unknown += 1;
    }
    const items = Array.from(counts.entries())
      .sort((a, b) => a[0].localeCompare(b[0]))
      .map(([code, count]) => ({ value: code, label: `${code} (${count})` }));
    if (unknown > 0) {
      items.push({ value: "__unknown__", label: `${pt("sub.filterRegionUnknown")} (${unknown})` });
    }
    return items;
  }, [scopedSourceNodes, pt]);

  const protoOptions = useMemo(() => {
    const counts = new Map<string, number>();
    for (const n of scopedSourceNodes) {
      const proto = (n.protocol ?? "").trim().toLowerCase();
      if (proto) counts.set(proto, (counts.get(proto) ?? 0) + 1);
    }
    return Array.from(counts.entries())
      .sort((a, b) => a[0].localeCompare(b[0]))
      .map(([proto, count]) => ({ value: proto, label: `${proto.toUpperCase()} (${count})` }));
  }, [scopedSourceNodes]);

  useEffect(() => {
    if (filterRegion !== "all" && !regionOptions.some((o) => o.value === filterRegion)) {
      setFilterRegion("all");
    }
  }, [filterRegion, regionOptions]);

  useEffect(() => {
    if (filterProto !== "all" && !protoOptions.some((o) => o.value === filterProto)) {
      setFilterProto("all");
    }
  }, [filterProto, protoOptions]);

  const hasExtraFilters =
    query.trim() !== "" || filterRegion !== "all" || filterStatus !== "all" || filterProto !== "all";

  const filteredNodes = useMemo(() => {
    const q = query.trim().toLowerCase();
    const statusOrder: Record<NodeStatusKind, number> = { healthy: 0, untested: 1, failed: 2 };
    return scopedSourceNodes
      .filter((n) => {
        if (filterRegion === "__unknown__") {
          if ((n.country_code ?? "").trim() !== "") return false;
        } else if (filterRegion !== "all") {
          if ((n.country_code ?? "").trim().toUpperCase() !== filterRegion) return false;
        }
        if (filterStatus !== "all" && classifyNodeStatus(n) !== filterStatus) {
          return false;
        }
        if (filterProto !== "all" && (n.protocol ?? "").trim().toLowerCase() !== filterProto) {
          return false;
        }
        if (!q) return true;
        return (
          n.name.toLowerCase().includes(q) ||
          n.server.toLowerCase().includes(q) ||
          n.protocol.toLowerCase().includes(q) ||
          (n.country_code ?? "").toLowerCase().includes(q) ||
          (n.exit_ip ?? "").toLowerCase().includes(q)
        );
      })
      .sort((a, b) => {
        const sa = classifyNodeStatus(a);
        const sb = classifyNodeStatus(b);
        if (sa !== sb) return statusOrder[sa] - statusOrder[sb];
        if (sa === "healthy") {
          const la = a.latency_ms ?? Number.MAX_SAFE_INTEGER;
          const lb = b.latency_ms ?? Number.MAX_SAFE_INTEGER;
          if (la !== lb) return la - lb;
        }
        if (a.is_orphaned !== b.is_orphaned) return a.is_orphaned ? 1 : -1;
        return a.name.localeCompare(b.name);
      });
  }, [scopedSourceNodes, filterRegion, filterStatus, filterProto, query]);

  return (
    <div className="proView">
      <div className="proCard">
        <div className="proGwHead">
          <div style={{ flex: "1 1 auto", minWidth: 0 }}>
            <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
              <strong>{pt("sub.gwStatus")}</strong>
              <span className={`proBadge ${status?.running ? "ok" : "warn"}`}>
                {status?.running ? pt("sub.gwRunning") : pt("sub.gwStopped")}
              </span>
              <span className="proBadge accent" title={pt("sub.gwFailClosedTip")}>
                {pt("sub.gwFailClosed")}
              </span>
            </div>
            <div className="muted small" style={{ marginTop: 4 }}>
              {pt("sub.gwDetail", {
                ver: status?.sing_box_version ?? "sing-box",
                active: status?.active_profiles ?? 0,
                policy: pt("sub.gwFailClosed"),
              })}
              {status?.running
                ? ` · ${status.listen_addr ?? `127.0.0.1:${status.port}`}`
                : ""}
              {status?.last_error ? ` · ${status.last_error}` : ""}
            </div>
          </div>
          <div className="proGwActions">
            {!status?.running ? (
              <button className="primary" disabled={gwBusy} onClick={() => void startGateway()}>
                {gwBusy ? pt("sub.gwStarting") : pt("sub.gwStart")}
              </button>
            ) : (
              <button
                className="ghost"
                disabled={gwBusy || (status.active_profiles ?? 0) > 0}
                title={(status.active_profiles ?? 0) > 0 ? pt("sub.gwStopBusyHint") : undefined}
                onClick={() => void stopGateway()}
              >
                {pt("sub.gwStop")}
              </button>
            )}
            <button className="ghost" disabled={refreshing} onClick={() => void refreshAll()}>
              <Icon name="refresh" size={14} /> {pt("sub.gwRefresh")}
            </button>
            <button className="ghost" onClick={toggleSetup}>
              {showSetup ? pt("sub.toggleSetupHide") : pt("sub.toggleSetupShow")}
            </button>
          </div>
        </div>
      </div>

      {showSetup && (
        <div className="proGrid2">
          <div className="proCard proSetupCard">
            <div className="proCardHead">
              <strong>{pt("sub.addCard")}</strong>
            </div>
            <div className="proFormRow" style={{ marginBottom: 8 }}>
              <input
                type="text"
                style={{ width: 160, flex: "0 1 180px" }}
                placeholder={pt("sub.namePlaceholder")}
                value={subName}
                onChange={(e) => setSubName(e.target.value)}
              />
              <input
                type="text"
                style={{ flex: 1 }}
                placeholder={pt("sub.urlPlaceholder")}
                value={subUrl}
                onChange={(e) => setSubUrl(e.target.value)}
              />
            </div>
            <div className="proSetupCardFoot">
              <button
                className="primary"
                disabled={syncingSub || !subUrl.trim()}
                onClick={() => void addAndSync()}
              >
                {syncingSub ? pt("sub.syncing") : pt("sub.saveAndSync")}
              </button>
            </div>
          </div>

          <div className="proCard proSetupCard">
            <div className="proCardHead">
              <strong>{pt("sub.importCard")}</strong>
            </div>
            <textarea
              rows={2}
              style={{ width: "100%", marginBottom: 8, resize: "vertical" }}
              placeholder={pt("sub.uriPlaceholder")}
              value={uriText}
              onChange={(e) => setUriText(e.target.value)}
            />
            <div className="proSetupCardFoot">
              <button
                className="ghost"
                disabled={importingUris || !uriText.trim()}
                onClick={() => void importUris()}
              >
                {importingUris ? pt("sub.importing") : pt("sub.importBtn")}
              </button>
            </div>
          </div>
        </div>
      )}

      {subs.length > 0 && (
        <div className="proCard">
          <div className="proCardHead" style={{ marginBottom: showSubs ? undefined : 0 }}>
            <strong>{pt("sub.listTitle", { n: subs.length })}</strong>
            <button type="button" className="ghost" onClick={toggleSubs}>
              {showSubs ? pt("sub.toggleSubsHide") : pt("sub.toggleSubsShow")}
            </button>
          </div>
          {showSubs && (
            <div className="col" style={{ gap: 8 }}>
              {subs.map((s) => {
                const count = nodes.filter((n) => n.subscription_id === s.id).length;
                const used = s.upload_bytes + s.download_bytes;
                return (
                  <div key={s.id} className="proSubCard">
                    <div style={{ minWidth: 0, flex: 1 }}>
                      <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
                        <strong>{s.name}</strong>
                        <span className="proBadge">{pt("sub.nodeCount", { n: count })}</span>
                        {s.total_bytes > 0 && (
                          <span className="muted small">
                            {fmtGb(used)} / {fmtGb(s.total_bytes)}
                          </span>
                        )}
                        {s.last_error && (
                          <span className="proBadge danger" title={s.last_error}>
                            {s.last_error}
                          </span>
                        )}
                      </div>
                      <div className="muted small" style={{ marginTop: 2, display: "flex", gap: 10, flexWrap: "wrap", alignItems: "center" }}>
                        <span>
                          {s.last_sync_at
                            ? pt("sub.lastSync", { time: s.last_sync_at.slice(0, 19).replace("T", " ") })
                            : pt("sub.neverSync")}
                        </span>
                        {fmtInterval(s.auto_update_minutes) && (
                          <span className="proBadge">{fmtInterval(s.auto_update_minutes)}</span>
                        )}
                        {s.url && (
                          <span
                            className="mono"
                            title={s.url}
                            style={{ maxWidth: 380, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", opacity: 0.75 }}
                          >
                            {s.url}
                          </span>
                        )}
                      </div>
                    </div>
                    <div className="row" style={{ gap: 6 }}>
                      <button
                        className="ghost"
                        disabled={syncingSub}
                        title={pt("sub.editSub")}
                        onClick={() => setEditingSub(s)}
                      >
                        <Icon name="pencil" size={14} /> {pt("sub.editSub")}
                      </button>
                      <button className="ghost" disabled={syncingSub} onClick={() => void syncSub(s.id)}>
                        <Icon name="refresh" size={14} /> {pt("sub.syncNow")}
                      </button>
                      <button
                        className="ghost"
                        disabled={syncingSub}
                        title={pt("sub.deleteSub")}
                        onClick={() => void removeSub(s.id)}
                      >
                        <Icon name="trash" size={14} />
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      <div className="proNodeToolbar">
        <div className="proNodeToolbarRow">
          <div className="proNodeSourceGroup">
            <Select
              className="proFilterSelect"
              value={filterSub}
              aria-label={pt("sub.filterSource")}
              onChange={(e) => setFilterSub(e.target.value)}
            >
              <option value="all">{pt("sub.filterAll", { n: nodes.length })}</option>
              <option value="manual">{pt("sub.filterManual", { n: manualCount })}</option>
              {subs.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.name} ({subNodeCounts.get(s.id) ?? 0})
                </option>
              ))}
            </Select>
            <label className="row" style={{ gap: 8, cursor: "pointer", whiteSpace: "nowrap", flexShrink: 0 }}>
              <Switch
                checked={orphanOnly}
                label={pt("sub.filterOrphan")}
                onChange={setOrphanOnly}
              />
              <span className="small muted">{pt("sub.filterOrphan")}</span>
            </label>
          </div>
          <button
            type="button"
            className="ghost"
            style={{ marginLeft: "auto", whiteSpace: "nowrap", flexShrink: 0 }}
            disabled={probingBatch || filteredNodes.length === 0}
            onClick={() => void probeBatch(filteredNodes.map((n) => n.id))}
          >
            <Icon name="probe" size={14} />{" "}
            {probingBatch ? pt("sub.probingAll") : pt("sub.probeAll", { n: filteredNodes.length })}
          </button>
        </div>

        <div className="proNodeSearchRow">
          <input
            type="search"
            style={{ flex: "1 1 240px", minWidth: 200 }}
            placeholder={pt("sub.searchPlaceholder")}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
          <Select
            className="proFilterSelectSm"
            value={filterRegion}
            aria-label={pt("sub.filterRegionAll")}
            onChange={(e) => setFilterRegion(e.target.value)}
          >
            <option value="all">{pt("sub.filterRegionAll")}</option>
            {regionOptions.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </Select>
          <Select
            className="proFilterSelectSm"
            value={filterStatus}
            aria-label={pt("sub.filterStatusAll")}
            onChange={(e) => setFilterStatus(e.target.value as "all" | NodeStatusKind)}
          >
            <option value="all">{pt("sub.filterStatusAll")}</option>
            <option value="healthy">{pt("sub.statusOk")}</option>
            <option value="failed">{pt("sub.statusFail")}</option>
            <option value="untested">{pt("sub.statusUntested")}</option>
          </Select>
          <Select
            className="proFilterSelectSm"
            value={filterProto}
            aria-label={pt("sub.filterProtoAll")}
            onChange={(e) => setFilterProto(e.target.value)}
          >
            <option value="all">{pt("sub.filterProtoAll")}</option>
            {protoOptions.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </Select>
          {hasExtraFilters && (
            <button
              type="button"
              className="ghost"
              style={{ whiteSpace: "nowrap" }}
              onClick={() => {
                setQuery("");
                setFilterRegion("all");
                setFilterStatus("all");
                setFilterProto("all");
              }}
            >
              {pt("sub.filterReset")}
            </button>
          )}
        </div>
      </div>

      <div className="proNodeTableWrap">
        {loading ? (
          <div style={{ padding: 24 }} className="muted">
            ...
          </div>
        ) : filteredNodes.length === 0 ? (
          <div style={{ padding: 24 }} className="muted">
            {pt("sub.emptyNodes")}
          </div>
        ) : (
          <table className="grid">
            <thead>
              <tr>
                <th>{pt("sub.colName")}</th>
                <th>{pt("sub.colProto")}</th>
                <th>{pt("sub.colAddr")}</th>
                <th>{pt("sub.colStatus")}</th>
                <th>{pt("sub.colLatency")}</th>
                <th>{pt("sub.colExit")}</th>
                <th>{pt("sub.colUdp")}</th>
                <th className="right">{pt("sub.colOps")}</th>
              </tr>
            </thead>
            <tbody>
              {filteredNodes.map((n) => {
                const statusKind = classifyNodeStatus(n);
                const stBadge = statusKind === "healthy" ? "ok" : statusKind === "failed" ? "danger" : "";
                const stLabel = statusKind === "healthy"
                  ? pt("sub.statusOk")
                  : statusKind === "failed"
                    ? pt("sub.statusFail")
                    : pt("sub.statusUntested");
                return (
                  <tr key={n.id}>
                    <td>
                      <div className="row" style={{ gap: 6, flexWrap: "wrap" }}>
                        <span title={n.name}>{n.name}</span>
                        {n.is_orphaned && (
                          <span className="proBadge warn">{pt("sub.badgeOrphan")}</span>
                        )}
                      </div>
                    </td>
                    <td>
                      <span className="proBadge">{n.protocol.toUpperCase()}</span>
                    </td>
                    <td className="mono small" title={`${n.server}:${n.port}`}>
                      {n.server}:{n.port}
                    </td>
                    <td>
                      <span className={`proBadge ${stBadge}`}>{stLabel}</span>
                    </td>
                    <td className="mono small">
                      {n.latency_ms != null ? `${n.latency_ms} ms` : "—"}
                    </td>
                    <td className="small">
                      {n.exit_ip ? (
                        <div>
                          <div className="mono">
                            {n.country_code ? `[${n.country_code}] ` : ""}
                            {n.exit_ip}
                          </div>
                          {n.timezone && (
                            <div className="muted" style={{ fontSize: 11 }}>
                              {n.timezone}
                            </div>
                          )}
                        </div>
                      ) : (
                        <span className="muted">—</span>
                      )}
                    </td>
                    <td className="small">{n.udp_supported ? "UDP" : "TCP"}</td>
                    <td className="right">
                      <div className="row" style={{ justifyContent: "flex-end", gap: 4 }}>
                        <button
                          className="ghost"
                          disabled={probingId === n.id || probingBatch}
                          title={pt("sub.probeOne")}
                          onClick={() => void probeOne(n.id)}
                        >
                          <Icon name="probe" size={14} />
                        </button>
                        <button
                          className="ghost"
                          title={pt("sub.editNode")}
                          onClick={() => setEditingNode(n)}
                        >
                          <Icon name="pencil" size={14} />
                        </button>
                        <button
                          className="ghost"
                          title={pt("sub.deleteNode")}
                          onClick={() => void deleteNode(n.id)}
                        >
                          <Icon name="trash" size={14} />
                        </button>
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </div>

      {editingSub && (
        <EditSubscriptionModal
          sub={editingSub}
          onSaved={loadAll}
          onClose={() => setEditingSub(null)}
        />
      )}
      {editingNode && (
        <EditNodeModal
          node={editingNode}
          onSaved={loadAll}
          onClose={() => setEditingNode(null)}
        />
      )}
    </div>
  );
}
