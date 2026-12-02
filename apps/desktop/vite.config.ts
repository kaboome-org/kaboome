import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  // brand/ (the logo) sits outside this app's folder.
  server: { port: 5173, strictPort: true, fs: { allow: ["../.."] } },
  build: { target: "safari16", sourcemap: false },
});
