"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";

const NAV = [
  { href: "/", label: "Threads" },
  { href: "/feed", label: "Feed" },
  { href: "/runs", label: "Runs" },
  { href: "/timers", label: "Timers" },
  { href: "/goals", label: "Goals" },
  { href: "/memory", label: "Memory" },
  { href: "/world", label: "World" },
  { href: "/control", label: "Control" },
];

export function Nav() {
  const pathname = usePathname();
  const isActive = (href: string) =>
    href === "/" ? pathname === "/" : pathname === href || pathname.startsWith(`${href}/`);
  return (
    <nav className="flex flex-1 flex-wrap items-center gap-1">
      {NAV.map((item) => {
        const active = isActive(item.href);
        return (
          <Link
            key={item.href}
            href={item.href}
            className={`relative rounded-lg px-3 py-1.5 text-sm transition ${
              active
                ? "bg-accent/12 font-medium text-accent"
                : "text-mist-dim hover:bg-ink-800/70 hover:text-mist"
            }`}
          >
            {item.label}
            {active ? (
              <span className="absolute inset-x-3 -bottom-[9px] h-px bg-accent shadow-[0_0_12px_rgba(255,180,84,0.9)]" />
            ) : null}
          </Link>
        );
      })}
    </nav>
  );
}
