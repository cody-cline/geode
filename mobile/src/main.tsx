import React from "react";
import ReactDOM from "react-dom/client";

// First, for the reason the desktop's `main.tsx` gives.
import "../../src/styles/global.css";
import "./phone.css";
import App from "./App";

// `?pretend` puts made-up computers behind the screens, which is how to look at
// them in a browser. Dev builds only: Vite drops the branch from the app.
if (import.meta.env.DEV && window.location.search.includes("pretend")) {
  const { pretend } = await import("./pretend");
  pretend();
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
