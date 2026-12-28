import type { Metadata } from "next";
import Link from "next/link";
import "./globals.css";
import { LiveProvider } from "@/lib/live";
import { ClockChip } from "@/components/ClockChip";

export const metadata: Metadata = {
  title: "Keeper — always-on agent console",
  description: "Test harness for the Keeper persistent agent sample",
};

const NAV = [
  { href: "/", label: "Threads" },
  { href: "/feed", label: "Feed" },
  { href: "/runs", label: "Runs" },
  { href: "/timers", label: "Timers" },
  { href: "/memory", label: "Memory" },
  { href: "/world", label: "World" },
  { href: "/control", label: "Control" },
];

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" className="h-full antialiased">
      <body className="min-h-full bg-zinc-50 text-zinc-900">
        <LiveProvider>
          <header className="sticky top-0 z-10 border-b border-zinc-200 bg-white/90 backdrop-blur">
            <div className="mx-auto flex max-w-6xl flex-wrap items-center gap-4 px-4 py-2">
              <Link href="/" className="text-sm font-semibold tracking-tight">
                Keeper
              </Link>
              <nav className="flex flex-1 flex-wrap items-center gap-1 text-sm">
                {NAV.map((item) => (
                  <Link
                    key={item.href}
                    href={item.href}
                    className="rounded px-2 py-1 text-zinc-600 hover:bg-zinc-100 hover:text-zinc-900"
                  >
                    {item.label}
                  </Link>
                ))}
              </nav>
              <ClockChip />
            </div>
          </header>
          <main className="mx-auto max-w-6xl px-4 py-6">{children}</main>
        </LiveProvider>
      </body>
    </html>
  );
}
