import React from "react";
import ReactDOM from "react-dom/client";
import { MonitorApp } from "./monitor";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <MonitorApp />
  </React.StrictMode>,
);
