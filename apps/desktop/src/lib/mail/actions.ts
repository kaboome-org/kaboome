import type { MailHeader } from "../api";

export function taskFromMail(row: MailHeader, messageId: string) {
  const title = row.title.replace(/[\p{Cc}\p{Cf}]/gu, " ").trim();
  const id = encodeURIComponent(row.id);
  const mid = /^<([^<>\s@]+)@([^<>\s@]+)>$/.exec(messageId);
  const notes = row.source === "gmail" ? "https://mail.google.com/mail/u/0/#all/" + id
    : row.source === "outlook" ? "https://outlook.office.com/mail/deeplink/read/" + id
    : mid ? "mid:" + encodeURIComponent(mid[1]) + "@" + encodeURIComponent(mid[2]) : "";
  return {title, notes};
}

export function presets(now: Date) {
  const day = (offset: number, hour: number) => new Date(now.getFullYear(), now.getMonth(), now.getDate()+offset, hour);
  return { tonight:day(0,19), tomorrow:day(1,9), monday:day((8-now.getDay())%7 || 7,9) };
}
