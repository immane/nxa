import "@xterm/xterm/css/xterm.css";
import "./globals.css";
import { I18nProvider } from "../components/I18n";
import { Analytics } from "@vercel/analytics/next";

export const metadata = {
  metadataBase: new URL("https://nxa.lam.wiki"),
  title: "nxa — Nano eXecution Agent",
  description: "One Rust runtime for a native terminal, an embedded Web client, and native macOS and Windows desktop apps. Small by design.",
  alternates: {
    canonical: "/",
    languages: {
      en: "/",
      "zh-Hans": "/?lang=zh-CN",
      "zh-Hant": "/?lang=zh-TW",
      ja: "/?lang=ja",
      ko: "/?lang=ko",
      de: "/?lang=de",
      fr: "/?lang=fr",
      es: "/?lang=es",
      ru: "/?lang=ru",
      "pt-BR": "/?lang=pt-BR",
      "x-default": "/",
    },
  },
  icons: { icon: "/assets/nxa-icon.svg" },
  openGraph: {
    title: "nxa — Nano eXecution Agent",
    description: "One Rust runtime for a native terminal, an embedded Web client, and native macOS and Windows desktop apps. Small by design.",
    type: "website",
    images: ["/assets/tui.png"],
  },
};

export const viewport = {
  themeColor: "#07080a",
  width: "device-width",
  initialScale: 1,
  maximumScale: 1,
  userScalable: false,
};

export default function RootLayout({ children }) {
  return (
    <html lang="en">
      <body>
        <I18nProvider>{children}</I18nProvider>
        <Analytics />
      </body>
    </html>
  );
}
