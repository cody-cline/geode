import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// The screens are the desktop app's, in `../src/manage`, and what they are
// made of is installed one folder up, so there is nothing to install here.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1430,
    strictPort: true,
    fs: { allow: [".."] },
    watch: { ignored: ["**/src-tauri/**"] },
  },
  build: { target: "es2022" },
});
