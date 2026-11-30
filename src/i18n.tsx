// Vietnamese and English UI text. The choice is stored locally; the default follows the system.
import { createContext, useContext, useState, type ReactNode } from "react";

export type Lang = "vi" | "en";

const vi = {
  appName: "CleanTale",
  navClean: "Dọn dẹp",
  navHistory: "Lịch sử",
  navSettings: "Cài đặt",

  reclaimable: "Có thể giải phóng",
  scanMeta: (groups: number, seconds: string) => `${groups} nhóm · quét trong ${seconds} giây`,
  scan: "Quét",
  rescan: "Quét lại",
  scanning: "Đang quét…",
  reviewAndClean: (size: string) => `Xem lại và dọn ${size}`,
  emptyTitle: "Xem máy bạn đang giữ bao nhiêu rác",
  emptyBody: "CleanTale chỉ xem bộ nhớ đệm và nhật ký của app. Quét không xoá gì cả.",
  cleanTitle: "Máy bạn đã gọn gàng",
  cleanBody: "Không có bộ nhớ đệm hay nhật ký cũ nào cần dọn lúc này.",
  tierSafe: "An toàn · chọn sẵn",
  tierReview: "Cần xem lại · không chọn sẵn",
  files: (n: number) => `${n.toLocaleString("vi-VN")} file`,
  keptRecent: (n: number) => `giữ ${n.toLocaleString("vi-VN")} file mới`,
  appRunning: "App đang chạy",
  selectAll: "Chọn tất cả",
  selectNone: "Bỏ chọn tất cả",
  large: "Dung lượng lớn",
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
};

export type Strings = typeof vi;

const en: Strings = {
  appName: "CleanTale",
  navClean: "Clean",
  navHistory: "History",
  navSettings: "Settings",

  reclaimable: "Space you can free",
  scanMeta: (groups, seconds) => `${groups} ${groups === 1 ? "group" : "groups"} · scanned in ${seconds} s`,
  scan: "Scan",
  rescan: "Scan again",
  scanning: "Scanning…",
  reviewAndClean: (size) => `Review and clean ${size}`,
  emptyTitle: "See how much junk your Mac is holding",
  emptyBody: "CleanTale only looks at app caches and logs. Scanning never removes anything.",
  cleanTitle: "Your Mac is tidy",
  cleanBody: "No old caches or logs to clean right now.",
  tierSafe: "Safe · selected",
  tierReview: "Review · not selected",
  files: (n) => `${n.toLocaleString("en-US")} ${n === 1 ? "file" : "files"}`,
  keptRecent: (n) => `keeps ${n.toLocaleString("en-US")} recent ${n === 1 ? "file" : "files"}`,
  appRunning: "App is running",
  selectAll: "Select all",
  selectNone: "Deselect all",
  large: "Large",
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
