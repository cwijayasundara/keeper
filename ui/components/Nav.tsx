"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import {
  IconFollowing,
  IconItems,
  IconRuns,
  IconSettings,
  IconSources,
  IconToday,
} from "./Icons";

const NAV = [
  { href: "/", label: "Today", Icon: IconToday },
  { href: "/following", label: "Following", Icon: IconFollowing },
  { href: "/sources", label: "Sources", Icon: IconSources },
  { href: "/items", label: "Items", Icon: IconItems },
  { href: "/runs", label: "Runs", Icon: IconRuns },
  { href: "/settings", label: "Settings", Icon: IconSettings },
];

export function Nav() {
  const pathname = usePathname();
  const isActive = (href: string) =>
    href === "/" ? pathname === "/" : pathname === href || pathname.startsWith(`${href}/`);
  return (
    <nav className="flex items-center gap-1 overflow-x-auto md:flex-col md:items-stretch md:gap-0.5 md:overflow-visible">
      {NAV.map(({ href, label, Icon }) => {
        const active = isActive(href);
        return (
          <Link
            key={href}
            href={href}
            prefetch
            aria-current={active ? "page" : undefined}
            className={`group flex shrink-0 items-center gap-2.5 rounded-xl px-3 py-2 text-sm transition-colors ${
              active
                ? "bg-canvas font-semibold text-ink"
                : "font-medium text-muted hover:bg-canvas/70 hover:text-ink"
            }`}
          >
            <Icon
              size={17}
              className={active ? "text-accent" : "text-faint group-hover:text-muted"}
            />
            {label}
          </Link>
        );
      })}
    </nav>
  );
}
