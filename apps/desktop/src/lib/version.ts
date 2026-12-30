// The installed version at the bottom of the sidebar, and where it leads.
import type { AppVersion } from "./api";

export const REPOSITORY = "https://github.com/kaboome-org/kaboome";

export const versionLabel = (v: AppVersion) => (v.commit ? `${v.version} (${v.commit})` : v.version);

/** The release notes; an automatic build has none of its own, so its commit. */
export const versionUrl = (v: AppVersion) => (v.commit ? `${REPOSITORY}/commit/${v.commit}` : `${REPOSITORY}/releases/tag/v${v.version}`);
