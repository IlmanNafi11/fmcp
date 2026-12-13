import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { BrowserRouter } from "react-router";
import { AnimateUIProvider } from "@animate-ui/react/provider";
import { APP_BASENAME } from "./lib/share";
import { App } from "./App";
import "./styles.css";

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      // Session data is short-lived; avoid refetch storms on focus.
      refetchOnWindowFocus: false,
    },
  },
});

const rootEl = document.getElementById("root");
if (!rootEl) throw new Error("missing #root element");

createRoot(rootEl).render(
  <StrictMode>
    <AnimateUIProvider>
      <QueryClientProvider client={queryClient}>
        <BrowserRouter basename={APP_BASENAME}>
          <App />
        </BrowserRouter>
      </QueryClientProvider>
    </AnimateUIProvider>
  </StrictMode>,
);
