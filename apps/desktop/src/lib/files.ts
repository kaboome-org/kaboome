/**
 * The `accept` filter for picking an OAuth client JSON (Google, Outlook).
 *
 * Android's picker filters by MIME type only (the WebView turns ".json" into
 * application/json), and a downloaded client_secret_….json is often stored as
 * application/octet-stream or text/plain there, so it shows up greyed out.
 * On Android any file can be picked; the backend checks the content anyway.
 */
export function jsonAccept(userAgent = navigator.userAgent): string | undefined {
  return /Android/i.test(userAgent) ? undefined : ".json,application/json";
}
