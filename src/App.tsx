/**
 * @license
 * SPDX-License-Identifier: Apache-2.0
 */

export default function App() {
  return (
    <div className="min-h-screen w-full bg-[#070a0f] flex flex-col">
      <header className="h-12 bg-[#0b0f16] border-b border-white/10 px-4 flex items-center justify-between text-slate-200 shrink-0">
        <div className="flex items-center gap-2.5 min-w-0">
          <svg viewBox="0 0 128 128" className="w-6 h-6 shrink-0" aria-hidden="true">
            <defs>
              <linearGradient id="asrsafe-hdr-bg" x1="0" y1="0" x2="1" y2="1">
                <stop offset="0%" stopColor="#0d9488" />
                <stop offset="100%" stopColor="#1d4ed8" />
              </linearGradient>
            </defs>
            <rect width="128" height="128" rx="30" fill="url(#asrsafe-hdr-bg)" />
            <rect
              x="2"
              y="2"
              width="124"
              height="124"
              rx="28"
              fill="none"
              stroke="rgba(255,255,255,0.22)"
              strokeWidth="2"
            />
            <path
              d="M46 56 V44 C46 34 54 27 64 27 C74 27 82 34 82 44 V56"
              fill="none"
              stroke="#ffffff"
              strokeWidth="9"
              strokeLinecap="round"
            />
            <rect x="34" y="54" width="60" height="46" rx="14" fill="#ffffff" />
            <circle cx="64" cy="77" r="7" fill="#0f172a" />
          </svg>
          <span className="font-semibold text-sm truncate">
            AsrSafe v1.0.0 — Rust + Slint (Этап 1)
          </span>
        </div>
        <span className="text-xs text-teal-400 font-medium whitespace-nowrap">
          UI-прототип Windows / Android
        </span>
      </header>
      <iframe
        title="AsrSafe v1.0.0 UI Prototype"
        src="/assets/aistudio/ui_asrsafe_v1_0_0_windows_android_fac53614.html"
        className="flex-1 w-full border-0"
      />
    </div>
  );
}
