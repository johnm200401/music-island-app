// Two languages, so each text simply carries both versions where it is used.
// The language is decided natively (src-tauri/src/lang.rs).

export type Language = "zh" | "en";

let english = false;

export const t = (zh: string, en: string) => (english ? en : zh);

/** Switch language and update the fixed texts in index.html, which hold the
 *  Chinese version inline and the English one in data-en / data-en-title. */
export function setLanguage(lang: Language) {
  english = lang === "en";
  document.documentElement.lang = english ? "en" : "zh-Hant";
  document.querySelectorAll<HTMLElement>("[data-en]").forEach((el) => {
    el.dataset.zh ??= el.textContent ?? "";
    el.textContent = t(el.dataset.zh, el.dataset.en!);
  });
  document.querySelectorAll<HTMLElement>("[data-en-title]").forEach((el) => {
    el.dataset.zhTitle ??= el.title;
    el.title = t(el.dataset.zhTitle, el.dataset.enTitle!);
  });
}
