import type { Metadata } from "next";
import Link from "next/link";
import "./globals.css";
import { LiveProvider } from "@/lib/live";
import { ClockChip } from "@/components/ClockChip";
import { Nav } from "@/components/Nav";
import { KillBanner } from "@/components/KillBanner";
import { AuthGate, SignOut } from "@/components/AuthGate";

export const metadata: Metadata = {
  title: "Keeper — always-on agent console",
  description: "Operations console for the Keeper persistent agent sample",
};

export default function RootLayout({ children }: { children: React.ReactNode }) {
  return (
    <html lang="en" className="h-full">
      <body className="min-h-full">
        <AuthGate>
          <LiveProvider>
          <header className="sticky top-0 z-20 border-b border-line/70 bg-ink-950/80 backdrop-blur-xl">
            <div className="mx-auto flex max-w-7xl flex-wrap items-center gap-x-5 gap-y-2 px-5 py-3">
              <Link href="/" className="flex items-center gap-2.5">
                <span className="flex h-8 w-8 items-center justify-center rounded-lg bg-gradient-to-br from-accent via-accent-soft to-rose text-sm font-black text-ink-950 shadow-[0_0_24px_rgba(255,180,84,0.35)]">
                  K
                </span>
                <span className="leading-tight">
                  <span className="block text-sm font-semibold tracking-wide text-mist">KEEPER</span>
                  <span className="block text-[10px] uppercase tracking-[0.22em] text-mist-faint">
                    agent ops console
                  </span>
                </span>
              </Link>
              <Nav />
              <SignOut />
              <ClockChip />
            </div>
          </header>
          <main className="mx-auto max-w-7xl px-5 py-7">
            <KillBanner />
            {children}
          </main>
          </LiveProvider>
        </AuthGate>
      </body>
    </html>
  );
}
