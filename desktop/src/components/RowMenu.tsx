// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Icon, type IconName } from "./Icon";

export interface RowMenuItem {
  key: string;
  icon: IconName;
  label: string;
  title?: string;
  danger?: boolean;
  disabled?: boolean;
  onClick: () => void;
}

type MenuPlace = { right: number; anchorTop: number; anchorBottom: number; up: boolean };

function placeMenu(btn: HTMLElement): MenuPlace {
  const r = btn.getBoundingClientRect();
  return {
    right: Math.max(8, window.innerWidth - r.right),
    anchorTop: r.top,
    anchorBottom: r.bottom,
    up: r.bottom + 240 > window.innerHeight && r.top > 240,
  };
}

export function RowMenu({ label, items }: { label: string; items: RowMenuItem[] }) {
  const btnRef = useRef<HTMLButtonElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [place, setPlace] = useState<MenuPlace | null>(null);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (target && (btnRef.current?.contains(target) || popRef.current?.contains(target))) return;
      setOpen(false);
    };
    const onScroll = () => setOpen(false);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        btnRef.current?.focus();
      }
    };
    document.addEventListener("mousedown", onDown);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("keydown", onKey);
    };
  }, [open]);

  if (items.length === 0) return null;

  return (
    <>
      <button
        ref={btnRef}
        type="button"
        className="icon rowMoreBtn"
        aria-label={label}
        title={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={(e) => {
          e.stopPropagation();
          if (open) {
            setOpen(false);
          } else if (btnRef.current) {
            setPlace(placeMenu(btnRef.current));
            setOpen(true);
          }
        }}
      >
        <Icon name="more" />
      </button>
      {open &&
        place &&
        createPortal(
          <div
            ref={popRef}
            role="menu"
            className="rowMenuPop"
            style={{
              right: place.right,
              ...(place.up
                ? { bottom: window.innerHeight - place.anchorTop + 4 }
                : { top: place.anchorBottom + 4 }),
            }}
          >
            {items.map((it) => (
              <button
                key={it.key}
                type="button"
                role="menuitem"
                className={it.danger ? "danger" : undefined}
                title={it.title ?? it.label}
                disabled={it.disabled}
                onClick={(e) => {
                  e.stopPropagation();
                  setOpen(false);
                  it.onClick();
                }}
              >
                <Icon name={it.icon} size={14} />
                <span>{it.label}</span>
              </button>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}
