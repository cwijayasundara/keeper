import type { Metadata } from "next";
import Link from "next/link";
import "./globals.css";
import { LiveProvider } from "@/lib/live";
import { ClockChip } from "@/components/ClockChip";
import { Nav } from "@/components/Nav";
import { KillBanner } from "@/components/KillBanner";
import { AuthGate, SignOut } from "@/components/AuthGate";

export const metadata: Metadata = {
  title: "Keeper — Daily Brief",
  description: "Monitored sites, extracted new items and a daily HTML news brief",
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" className="h-full">
      <body className="min-h-full bg-canvas text-ink antialiased">
        <AuthGate>
          <LiveProvider>
            <div className="min-h-screen md:flex">
              {/* Desktop sidebar */}
              <aside className="sticky top-0 hidden h-screen w-[228px] shrink-0 flex-col border-r border-line bg-surface px-3.5 py-5 md:flex">
                <Link href="/" className="mb-7 flex items-center gap-2.5 px-2">
                  <span className="flex h-8 w-8 items-center justify-center rounded-[9px] bg-accent text-sm font-black text-white shadow-[0_4px_12px_-4px_rgba(224,54,44,0.6)]">
                    K
                  </span>
                  <span className="leading-none">
                    <span className="block text-[17px] font-bold tracking-[-0.02em] text-ink">
                      Keeper
                    </span>
                    <span className="mt-1 block text-[9px] font-semibold uppercase tracking-[0.18em] text-faint">
                      Daily Brief
                    </span>
                  </span>
                </Link>
                <Nav />
                <div className="mt-auto space-y-2.5 border-t border-line px-2 pt-4">
                  <ClockChip />
                  <div className="flex items-center justify-between">
                    <span className="text-[10px] uppercase tracking-[0.12em] text-faint">
                      Newsroom
                    </span>
                    <SignOut />
                  </div>
                </div>
              </aside>

              {/* Main column */}
              <div className="min-w-0 flex-1">
                {/* Mobile top bar */}
                <header className="sticky top-0 z-20 border-b border-line bg-surface/90 backdrop-blur-xl md:hidden">
                  <div className="flex items-center justify-between gap-3 px-4 py-3">
                    <Link href="/" className="flex items-center gap-2">
                      <span className="flex h-7 w-7 items-center justify-center rounded-lg bg-accent text-xs font-black text-white">
                        K
                      </span>
                      <span className="text-[15px] font-bold tracking-tight text-ink">Keeper</span>
                    </Link>
                    <div className="flex items-center gap-3">
                      <ClockChip />
                      <SignOut />
                    </div>
                  </div>
                  <div className="px-3 pb-2">
                    <Nav />
                  </div>
                </header>

                <main className="mx-auto w-full max-w-[1120px] px-4 py-6 sm:px-6 md:px-8 md:py-8">
                  <KillBanner />
                  {children}
                </main>
              </div>
            </div>
          </LiveProvider>
        </AuthGate>
      </body>
    </html>
  );
}
