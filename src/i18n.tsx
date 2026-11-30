// Vietnamese and English UI text. The choice is stored locally; the default follows the system.
import { createContext, useContext, useState, type ReactNode } from "react";

export type Lang = "vi" | "en";

const vi = {
  appName: "CleanTale",
  navClean: "Dọn dẹp",
  navHistory: "Lịch sử",
  navSettings: "Cài đặt",

  scan: "Quét",
  rescan: "Quét lại",
  scanning: "Đang quét…",
  emptyTitle: "Xem máy bạn đang giữ bao nhiêu rác",
  emptyBody: "CleanTale chỉ xem bộ nhớ đệm và nhật ký của app. Quét không xoá gì cả.",
  cleanTitle: "Máy bạn đã gọn gàng",
  cleanBody: "Không có bộ nhớ đệm hay nhật ký cũ nào cần dọn lúc này.",
  files: (n: number) => `${n.toLocaleString("vi-VN")} file`,
  keptRecent: (n: number) => `giữ ${n.toLocaleString("vi-VN")} file mới`,
  appRunning: "App đang chạy",
  selectAll: "Chọn tất cả",
  selectNone: "Bỏ chọn tất cả",
  unavailable: (names: string) => `Chưa đọc được: ${names}.`,
  neverTouched: "Không bao giờ đụng: Documents, Desktop, Ảnh, mật khẩu, dữ liệu app không phải bộ nhớ đệm.",

  reviewTitle: (size: string, groups: number) => `Dọn ${size} từ ${groups} nhóm`,
  reviewBody: "Xem lại danh sách trước khi dọn. Mọi thứ được chuyển vào Thùng rác, bạn khôi phục được.",
  reviewRunning: "Một số app đang chạy. Nhóm của chúng sẽ được bỏ qua.",
  reviewRules:
    "Tự bỏ qua file vừa thay đổi, app đang chạy và thư mục được bảo vệ. Mỗi lần dọn được ghi vào lịch sử.",
  cancel: "Huỷ",
  moveToTrash: (size: string) => `Chuyển ${size} vào Thùng rác`,
  cleaning: "Đang dọn…",
  result: (size: string, files: number) => `Đã chuyển ${size} (${files.toLocaleString("vi-VN")} file) vào Thùng rác.`,
  resultSkipped: (n: number) => `Bỏ qua ${n} nhóm.`,
  resultFailed: (n: number) => `${n} mục không chuyển được.`,

  historyTitle: "Lịch sử dọn",
  historyEmpty: "Chưa dọn lần nào. Lịch sử mỗi lần dọn sẽ hiện ở đây.",
  historyRow: (size: string, files: number) => `${size} · ${files.toLocaleString("vi-VN")} file`,

  settingsTitle: "Cài đặt",
  tabGeneral: "Chung",
  tabAccess: "Quyền truy cập",
  tabRules: "Quy tắc",
  tabAbout: "Giới thiệu",
  language: "Ngôn ngữ",
  appearance: "Giao diện",
  themeSystem: "Theo hệ thống",
  themeLight: "Sáng",
  themeDark: "Tối",
  accessNotNeeded: "Bản này không chạy trong sandbox nên không cần cấp quyền thư mục.",
  accessReady: "Đã đọc được thư mục Library.",
  accessNeeded: "Chưa có quyền đọc thư mục Library.",
  grant: "Cấp quyền",
  regrant: "Cấp lại quyền",
  ruleAge: (hours: number) => (hours >= 48 ? `Chỉ file cũ hơn ${hours / 24} ngày` : `Chỉ file cũ hơn ${hours} giờ`),
  tagline: "Dọn bộ nhớ đệm và nhật ký cũ của app một cách an toàn.",
  version: (v: string) => `Phiên bản ${v}`,
  privacy: "Không thu thập dữ liệu. Mọi thứ chạy trên máy bạn. Mã nguồn mở, giấy phép MIT.",
  updates: "Cập nhật qua App Store / Microsoft Store.",

  onboardTitle: "Cho phép CleanTale xem bộ nhớ đệm",
  onboardBody:
    "macOS yêu cầu bạn tự chọn thư mục cho app. Hãy chọn thư mục nhà của bạn (hoặc Library) một lần. CleanTale chỉ đọc bộ nhớ đệm và nhật ký trong Library, không đụng tới tài liệu hay ảnh.",
  onboardButton: "Chọn thư mục",
  panelMessage: "Chọn thư mục nhà của bạn (hoặc Library), rồi bấm Cho phép",
  panelPrompt: "Cho phép",
  wrongFolder: "Thư mục này không chứa Library. Hãy chọn thư mục nhà của bạn.",
  stillNoAccess: "Vẫn chưa đọc được thư mục Library. Hãy thử lại.",

  errorPrefix: "Có lỗi xảy ra:",

  navOverview: "Tổng quan",
  navSectionClean: "Dọn dẹp",
  navSectionActivity: "Hoạt động",
  scanReadOnly: "Quét chỉ đọc, không thay đổi gì trên ổ đĩa.",
  scanningBody: "Chỉ đọc, chưa thay đổi gì trên ổ đĩa.",
  cancelScan: "Huỷ",
  notScanned: "Chưa quét trong phiên này",
  scannedMeta: (time: string, seconds: string, groups: number) =>
    `Quét lúc ${time} · mất ${seconds} giây · ${groups} nhóm`,
  byApp: "Phân bổ theo app",
  rankingTitle: "Xếp hạng theo dung lượng",
  filterAll: "Tất cả",
  filterSafe: "An toàn",
  filterReview: "Cần xem lại",
  otherGroups: (n: number) => `${n} nhóm khác`,
  ofTotal: (pct: string) => `${pct} tổng số`,
  groupsCount: (n: number) => `${n} nhóm`,
  canFree: "Có thể dọn",
  statGroups: "Nhóm",
  statFiles: "Tệp có thể dọn",
  whySafe: "Vì sao an toàn",
  tagSafe: "An toàn",
  tagReview: "Lớn · cần xem",
  selectedSummary: (size: string, n: number) => `Đã chọn ${size} · ${n} nhóm`,
  selectedNone: "Chưa chọn nhóm nào",
  footerNote: "Chuyển vào Thùng rác, khôi phục được. App đang chạy được bỏ qua.",
  reviewAndTrash: "Xem lại & chuyển vào Thùng rác",
  chartLabel: "Biểu đồ vòng: dung lượng có thể dọn theo nhóm",
  emptyFilter: "Không có nhóm nào trong mục này.",
  selectedElsewhere: (n: number) => `Gồm ${n} nhóm không hiện trong danh sách này.`,
  ruleEmpty: "Mục này không có gì cần dọn lúc này.",
  fontLicense: "Phông chữ Be Vietnam Pro dùng giấy phép SIL Open Font License 1.1.",
  historyTotal: (size: string) => `Đã chuyển vào Thùng rác qua các lần dưới đây: ${size}`,
};

export type Strings = typeof vi;

const en: Strings = {
  appName: "CleanTale",
  navClean: "Clean",
  navHistory: "History",
  navSettings: "Settings",

  scan: "Scan",
  rescan: "Scan again",
  scanning: "Scanning…",
  emptyTitle: "See how much junk your Mac is holding",
  emptyBody: "CleanTale only looks at app caches and logs. Scanning never removes anything.",
  cleanTitle: "Your Mac is tidy",
  cleanBody: "No old caches or logs to clean right now.",
  files: (n) => `${n.toLocaleString("en-US")} ${n === 1 ? "file" : "files"}`,
  keptRecent: (n) => `keeps ${n.toLocaleString("en-US")} recent ${n === 1 ? "file" : "files"}`,
  appRunning: "App is running",
  selectAll: "Select all",
  selectNone: "Deselect all",
  unavailable: (names) => `Can't read yet: ${names}.`,
  neverTouched: "Never touched: Documents, Desktop, Photos, passwords, app data that isn't cache.",

  reviewTitle: (size, groups) => `Clean ${size} from ${groups} ${groups === 1 ? "group" : "groups"}`,
  reviewBody: "Check the list before cleaning. Everything goes to the Trash, so you can restore it.",
  reviewRunning: "Some apps are running. Their groups will be skipped.",
  reviewRules: "Recently changed files, running apps and protected folders are skipped. Every run is saved to history.",
  cancel: "Cancel",
  moveToTrash: (size) => `Move ${size} to Trash`,
  cleaning: "Cleaning…",
  result: (size, files) => `Moved ${size} (${files.toLocaleString("en-US")} ${files === 1 ? "file" : "files"}) to the Trash.`,
  resultSkipped: (n) => `Skipped ${n} ${n === 1 ? "group" : "groups"}.`,
  resultFailed: (n) => `${n} ${n === 1 ? "item" : "items"} couldn't be moved.`,

  historyTitle: "Cleaning history",
  historyEmpty: "Nothing cleaned yet. Each run will show up here.",
  historyRow: (size, files) => `${size} · ${files.toLocaleString("en-US")} ${files === 1 ? "file" : "files"}`,

  settingsTitle: "Settings",
  tabGeneral: "General",
  tabAccess: "Access",
  tabRules: "Rules",
  tabAbout: "About",
  language: "Language",
  appearance: "Appearance",
  themeSystem: "System",
  themeLight: "Light",
  themeDark: "Dark",
  accessNotNeeded: "This build doesn't run in the sandbox, so no folder grant is needed.",
  accessReady: "The Library folder can be read.",
  accessNeeded: "No access to the Library folder yet.",
  grant: "Grant access",
  regrant: "Grant again",
  ruleAge: (hours) => (hours >= 48 ? `Only files older than ${hours / 24} days` : `Only files older than ${hours} hours`),
  tagline: "Safely clean old app caches and logs.",
  version: (v) => `Version ${v}`,
  privacy: "No data collection. Everything runs on your Mac. Open source, MIT license.",
  updates: "Updates come from the App Store / Microsoft Store.",

  onboardTitle: "Let CleanTale see app caches",
  onboardBody:
    "macOS asks you to pick folders for apps yourself. Choose your home folder (or Library) once. CleanTale only reads caches and logs inside Library, never your documents or photos.",
  onboardButton: "Choose folder",
  panelMessage: "Choose your home folder (or Library), then click Allow",
  panelPrompt: "Allow",
  wrongFolder: "That folder doesn't contain Library. Choose your home folder.",
  stillNoAccess: "The Library folder still can't be read. Try again.",

  errorPrefix: "Something went wrong:",

  navOverview: "Overview",
  navSectionClean: "Clean",
  navSectionActivity: "Activity",
  scanReadOnly: "Scanning only reads. Nothing on your disk changes.",
  scanningBody: "Read-only. Nothing on your disk has changed.",
  cancelScan: "Cancel",
  notScanned: "Not scanned in this session",
  scannedMeta: (time, seconds, groups) =>
    `Scanned at ${time} · took ${seconds} s · ${groups} ${groups === 1 ? "group" : "groups"}`,
  byApp: "Space by app",
  rankingTitle: "Ranked by size",
  filterAll: "All",
  filterSafe: "Safe",
  filterReview: "Review",
  otherGroups: (n) => `${n} other ${n === 1 ? "group" : "groups"}`,
  ofTotal: (pct) => `${pct} of total`,
  groupsCount: (n) => `${n} ${n === 1 ? "group" : "groups"}`,
  canFree: "Can be freed",
  statGroups: "Groups",
  statFiles: "Files to clean",
  whySafe: "Why it's safe",
  tagSafe: "Safe",
  tagReview: "Large · review",
  selectedSummary: (size, n) => `${size} selected · ${n} ${n === 1 ? "group" : "groups"}`,
  selectedNone: "Nothing selected",
  footerNote: "Moves to the Trash, so you can restore it. Running apps are skipped.",
  reviewAndTrash: "Review & move to Trash",
  chartLabel: "Donut chart: space you can free, by group",
  emptyFilter: "No groups in this view.",
  selectedElsewhere: (n) => `Includes ${n} ${n === 1 ? "group" : "groups"} not shown in this list.`,
  ruleEmpty: "Nothing to clean here right now.",
  fontLicense: "The Be Vietnam Pro font is licensed under the SIL Open Font License 1.1.",
  historyTotal: (size) => `Moved to Trash across these runs: ${size}`,
};

const STORAGE_KEY = "cleantale.lang";

function initialLang(): Lang {
  const saved = localStorage.getItem(STORAGE_KEY);
  if (saved === "vi" || saved === "en") return saved;
  return navigator.language.toLowerCase().startsWith("vi") ? "vi" : "en";
}

const Ctx = createContext<{ lang: Lang; t: Strings; setLang: (l: Lang) => void } | null>(null);

export function LanguageProvider({ children }: { children: ReactNode }) {
  const [lang, setLangState] = useState<Lang>(initialLang);
  const setLang = (l: Lang) => {
    localStorage.setItem(STORAGE_KEY, l);
    setLangState(l);
  };
  return <Ctx.Provider value={{ lang, t: lang === "vi" ? vi : en, setLang }}>{children}</Ctx.Provider>;
}

export function useI18n() {
  const ctx = useContext(Ctx);
  if (!ctx) throw new Error("useI18n outside LanguageProvider");
  return ctx;
}
