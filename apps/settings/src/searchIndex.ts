import type { SectionId } from "./icons";
import type { Texts } from "./i18n";

export interface SearchEntry {
  id: string;
  section: SectionId;
  targetId: string;
  title: (t: Texts) => string;
  hint?: (t: Texts) => string;
  keywords: string;
}

function fold(text: string): string {
  return text
    .replace(/İ/g, "i")
    .replace(/I/g, "i")
    .replace(/ı/g, "i")
    .replace(/[ğĞ]/g, "g")
    .replace(/[şŞ]/g, "s")
    .replace(/[üÜ]/g, "u")
    .replace(/[öÖ]/g, "o")
    .replace(/[çÇ]/g, "c")
    .toLowerCase();
}

export const SEARCH_ENTRIES: readonly SearchEntry[] = [
  // Appearance
  { id: "theme", section: "appearance", targetId: "card-theme", title: (t) => t.appearance, hint: (t) => t.themeLiquidGlass, keywords: "theme dark light glass liquid frosted tema gorunum karanlik aydinlik" },
  { id: "icon-style", section: "appearance", targetId: "card-icons", title: (t) => t.iconStyle, hint: (t) => t.iconStyleHint, keywords: "icon style squircle finder explorer simge stili dosya gezgini" },
  { id: "wallpapers", section: "appearance", targetId: "card-wallpapers", title: (t) => t.wallpaperGalleryTitle, keywords: "wallpaper background slideshow duvar kagidi arkaplan" },
  // Dock
  { id: "dock-position", section: "dock", targetId: "card-dock-layout", title: (t) => t.dockPosition, hint: (t) => t.size, keywords: "dock position left right bottom monitor size magnification gap konum boyut buyutme" },
  { id: "dock-shimmer", section: "dock", targetId: "card-dock-layout", title: (t) => t.dockShimmer, hint: (t) => t.dockShimmerHint, keywords: "shimmer glass shine animation parilti animasyon" },
  { id: "dock-hiding", section: "dock", targetId: "card-dock-behavior", title: (t) => t.dockHidingMode, hint: (t) => t.dockReserveSpace, keywords: "autohide automatic intelligent always visible reserve space work area gizle otomatik alan ayir bosluk" },
  { id: "separate-pinned", section: "dock", targetId: "card-dock-behavior", title: (t) => t.separatePinned, hint: (t) => t.separatePinnedHint, keywords: "separator divider pinned ayirici cizgi sabit" },
  { id: "mascot", section: "dock", targetId: "card-dock-behavior", title: (t) => t.mascot, hint: (t) => t.mascotHint, keywords: "mascot crab cat fox capybara capture screenshot maskot ekran goruntusu" },
  { id: "dock-items", section: "dock", targetId: "card-dock-items", title: (t) => t.dockItems, keywords: "start explorer downloads trash shortcuts folder baslat indirilenler cop kutusu" },
  // Widgets
  { id: "weather", section: "widgets", targetId: "weather-settings", title: (t) => t.weatherTitle, hint: (t) => t.weatherHint, keywords: "weather temperature celsius fahrenheit city glass compact sky hava durumu sicaklik sehir" },
  { id: "dock-clock", section: "widgets", targetId: "card-dock-clock", title: (t) => t.dockClockTitle, hint: (t) => t.dockClockHint, keywords: "clock time date dock saat tarih" },
  { id: "dock-status", section: "widgets", targetId: "card-dock-status", title: (t) => t.dockStatusTitle, hint: (t) => t.dockStatusHint, keywords: "status volume sound network bluetooth battery dock durum ses ag pil" },
  // Menu Bar
  { id: "menubar-toggle", section: "menubar", targetId: "card-menubar", title: (t) => t.menuBar, hint: (t) => t.menuBarHint, keywords: "menu bar top bar hide clearance ust bar menu cubugu" },
  { id: "menubar-island", section: "menubar", targetId: "card-menubar", title: (t) => t.islandStyle, hint: (t) => t.menuBarMusicHint, keywords: "music dynamic island notch bubble visualizer shelf muzik ada" },
  { id: "menubar-right", section: "menubar", targetId: "card-menubar", title: (t) => t.menuBarRightItems, hint: (t) => t.menuBarRightItemsHint, keywords: "tray hidden icons clock search right items sag kisim gizli simgeler" },
  // AI Usage
  { id: "ai-usage-bar", section: "aiUsage", targetId: "card-ai-menubar", title: (t) => t.aiUsageMenuBarTitle, hint: (t) => t.aiUsageStyleHint, keywords: "ai usage claude codex gemini menu bar detailed simple yapay zeka kullanim grafik" },
  { id: "ai-usage-dock", section: "aiUsage", targetId: "card-ai-dock", title: (t) => t.aiUsageDockTitle, hint: (t) => t.aiUsageStyleHint, keywords: "ai usage dock position chart graph detailed simple yapay zeka dock konum grafik" },
  // Start Menu
  { id: "start-menu", section: "start", targetId: "card-start-main", title: (t) => t.startMenuTitle, hint: (t) => t.startMenuCustomHint, keywords: "start menu search frequent layout grid categories baslat menusu arama sik kullanilan" },
  { id: "start-pinned", section: "start", targetId: "card-start-pinned", title: (t) => t.startMenuShowPinned, hint: (t) => t.startMenuPinnedRowsHint, keywords: "pinned rows top scroll bar sabitlenenler satir ust" },
  { id: "start-categories", section: "start", targetId: "card-start-categories", title: (t) => t.startMenuCustomCategories, keywords: "categories custom default hide kategori ozel varsayilan" },
  { id: "start-context", section: "start", targetId: "card-start-context", title: (t) => t.startMenuContextMenu, hint: (t) => t.startMenuDirectUninstallHint, keywords: "right click uninstall admin shortcut context menu sag tik kaldir" },
  // Windows
  { id: "genie", section: "windows", targetId: "card-windows-genie", title: (t) => t.genie, hint: (t) => t.genieHint, keywords: "genie minimize animation workspace thumbnails pencere animasyon" },
  { id: "alt-tab", section: "windows", targetId: "card-windows-alttab", title: (t) => t.altTabTitle, hint: (t) => t.altTabCustomHint, keywords: "alt tab switcher thumbnails pencere degistirici" },
  { id: "win-tab", section: "windows", targetId: "card-windows-wintab", title: (t) => t.winTabTitle, hint: (t) => t.winTabCustomHint, keywords: "win tab task view virtual desktop masaustu gorunumu" },
  // Panels (Notifications & Control Center)
  { id: "notifications", section: "panels", targetId: "card-panels-notif", title: (t) => t.notificationCenterTitle, hint: (t) => t.notificationsCustomToastsHint, keywords: "notifications toast calendar focus dnd bildirim takvim odak" },
  { id: "control-center", section: "panels", targetId: "card-panels-control", title: (t) => t.controlCenterTitle, hint: (t) => t.menuBarControlCenterHint, keywords: "control center quick settings volume mixer wifi bluetooth denetim merkezi ses mikseri" },
  { id: "accessories", section: "panels", targetId: "card-panels-accessories", title: (t) => t.accessoryBattery, hint: (t) => t.accessoryWidgetOnClickHint, keywords: "accessories headset mouse battery bluetooth aksesuar pil" },
  // System
  { id: "autostart-admin", section: "system", targetId: "card-system-general", title: (t) => t.autostart, hint: (t) => t.runAsAdminHint, keywords: "autostart startup admin administrator language baslangic yonetici dil" },
  { id: "updates", section: "system", targetId: "card-system-updates", title: (t) => t.updates, hint: (t) => t.checkUpdatesHint, keywords: "updates version guncelleme surum" },
  { id: "backup", section: "system", targetId: "card-system-backup", title: (t) => t.backupTitle, keywords: "export import backup diagnostics json copy yedek disari iceri tani" },
  { id: "json-editor", section: "system", targetId: "card-system-configs", title: (t) => t.detailedConfigsTitle, keywords: "json config file detailed ayar dosyasi" },
  { id: "reset", section: "system", targetId: "card-system-reset", title: (t) => t.reset, hint: (t) => t.resetHint, keywords: "reset factory defaults sifirla" },
];

export function searchSettings(query: string, t: Texts): SearchEntry[] {
  const q = fold(query.trim());
  if (!q) return [];
  const terms = q.split(/\s+/).filter(Boolean);
  return SEARCH_ENTRIES.filter((entry) => {
    const hay = fold(
      `${entry.title(t)} ${entry.hint ? entry.hint(t) : ""} ${entry.keywords}`,
    );
    return terms.every((term) => hay.includes(term));
  });
}
