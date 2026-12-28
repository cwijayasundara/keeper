import type { SVGProps } from "react";

type IconProps = SVGProps<SVGSVGElement> & { size?: number };

function base({ size = 18, ...props }: IconProps, children: React.ReactNode) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      {...props}
    >
      {children}
    </svg>
  );
}

export const IconToday = (p: IconProps) =>
  base(p, <><rect x="3" y="4" width="18" height="16" rx="2.5" /><path d="M7 8h6M7 12h10M7 16h10" /></>);

export const IconSources = (p: IconProps) =>
  base(p, <><path d="M4 11a9 9 0 0 1 9 9" /><path d="M4 4a16 16 0 0 1 16 16" /><circle cx="5" cy="19" r="1.2" fill="currentColor" stroke="none" /></>);

export const IconItems = (p: IconProps) =>
  base(p, <><path d="M4 6h16M4 12h16M4 18h10" /></>);

export const IconRuns = (p: IconProps) =>
  base(p, <><path d="M3 12h4l2.5-6 4 12L16 12h5" /></>);

export const IconSettings = (p: IconProps) =>
  base(p, <><path d="M4 7h10M18 7h2M4 17h2M10 17h10" /><circle cx="16" cy="7" r="2" /><circle cx="8" cy="17" r="2" /></>);

export const IconSearch = (p: IconProps) =>
  base(p, <><circle cx="11" cy="11" r="6.5" /><path d="m16 16 4.5 4.5" /></>);

export const IconDownload = (p: IconProps) =>
  base(p, <><path d="M12 4v11M7.5 11.5 12 16l4.5-4.5M5 20h14" /></>);

export const IconExternal = (p: IconProps) =>
  base(p, <><path d="M14 4h6v6M20 4l-9 9M18 14v4a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4" /></>);

export const IconSpark = (p: IconProps) =>
  base(p, <><path d="M12 3l1.8 4.9L19 9.7l-5.2 1.8L12 16.4l-1.8-4.9L5 9.7l5.2-1.8L12 3Z" /><path d="M18.5 15.5l.8 2 2 .8-2 .8-.8 2-.8-2-2-.8 2-.8.8-2Z" /></>);

export const IconPlus = (p: IconProps) => base(p, <><path d="M12 5v14M5 12h14" /></>);

export const IconEdit = (p: IconProps) =>
  base(p, <><path d="M4 20h4l10.5-10.5a2.1 2.1 0 0 0-3-3L5 17v3Z" /><path d="m14 7 3 3" /></>);

export const IconTrash = (p: IconProps) =>
  base(p, <><path d="M4 7h16M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M10 11v6M14 11v6" /></>);

export const IconPause = (p: IconProps) => base(p, <><path d="M9 5v14M15 5v14" /></>);
export const IconPlay = (p: IconProps) => base(p, <><path d="M7 5l12 7-12 7V5Z" /></>);

export const IconRefresh = (p: IconProps) =>
  base(p, <><path d="M20 11a8 8 0 1 0-2.3 6.3" /><path d="M20 5v6h-6" /></>);

export const IconCheck = (p: IconProps) => base(p, <><path d="m5 12.5 4.5 4.5L19 7" /></>);
export const IconArrowLeft = (p: IconProps) => base(p, <><path d="M19 12H5M11 6l-6 6 6 6" /></>);
export const IconArrowRight = (p: IconProps) => base(p, <><path d="M5 12h14M13 6l6 6-6 6" /></>);
export const IconChevronDown = (p: IconProps) => base(p, <><path d="m6 9 6 6 6-6" /></>);
export const IconX = (p: IconProps) => base(p, <><path d="M6 6l12 12M18 6 6 18" /></>);
export const IconInbox = (p: IconProps) =>
  base(p, <><path d="M4 13h4l1.5 3h5L16 13h4" /><path d="M5.5 5h13L20 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2v-5L5.5 5Z" /></>);
export const IconClock = (p: IconProps) =>
  base(p, <><circle cx="12" cy="12" r="8.5" /><path d="M12 7.5V12l3 2" /></>);
export const IconStar = (p: IconProps) =>
  base(p, <><path d="m12 4 2.4 5 5.6.8-4 3.9.9 5.5L12 16.6 7.1 19.2 8 13.7 4 9.8 9.6 9 12 4Z" /></>);
export const IconBookmark = (p: IconProps) =>
  base(p, <><path d="M6 4h12v17l-6-4-6 4V4Z" /></>);
export const IconXLogo = ({ size = 18, ...props }: IconProps) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" {...props}>
    <path d="M17.53 3h3.02l-6.6 7.54L21.75 21h-6.07l-4.76-6.22L5.47 21H2.45l7.06-8.07L2.25 3h6.22l4.3 5.69L17.53 3Zm-1.06 16.2h1.67L7.65 4.72H5.86L16.47 19.2Z" />
  </svg>
);

export const IconBluesky = ({ size = 18, ...props }: IconProps) => (
  <svg width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true" {...props}>
    <path d="M12 10.8c-1.9-3.7-5.6-6.9-7.6-5.7-1.6 1-1.9 4.6-1.1 7.3.6 2 1.8 3.4 3.2 4.2-1.5.4-2.8 1.4-2.4 3.1.4 1.8 2.6 2.2 4.2 1.2 2-1.2 3.2-3.5 3.7-5.1.5 1.6 1.7 3.9 3.7 5.1 1.6 1 3.8.6 4.2-1.2.4-1.7-.9-2.7-2.4-3.1 1.4-.8 2.6-2.2 3.2-4.2.8-2.7.5-6.3-1.1-7.3-2-1.2-5.7 2-7.6 5.7Z" />
  </svg>
);

export const IconFollowing = (p: IconProps) =>
  base(p, <><circle cx="9" cy="8" r="3.2" /><path d="M3.5 20a5.5 5.5 0 0 1 11 0" /><circle cx="17" cy="9.5" r="2.4" /><path d="M15.8 14.6A4.6 4.6 0 0 1 20.5 19" /></>);

export const IconAlert = (p: IconProps) =>
  base(p, <><path d="M12 4 3 20h18L12 4Z" /><path d="M12 10v4M12 17v.5" /></>);
