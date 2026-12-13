import { useQuery, type QueryClient } from "@tanstack/react-query";
import { api } from "../api/client";
import { APP_BASENAME } from "./share.ts";

/**
 * `GET /api/me` response: the signed-in admin's email plus the
 * deployment origin (`public_base_url`, D6) connect guides build on.
 * `null` when unset — fall back to `window.location.origin`.
 */
export interface Me {
  email: string;
  public_base_url: string | null;
}

export const ME_QUERY_KEY = ["me"] as const;

/**
 * Current admin session. `retry: false` — a 401 here means "logged out",
 * handled by the route guard (Login page), not by retrying.
 */
export function useMe() {
  return useQuery<Me>({
    queryKey: ME_QUERY_KEY,
    queryFn: () => api<Me>("/api/me"),
    retry: false,
    staleTime: 30_000,
  });
}

/**
 * Log out and wipe client state. Clearing the react-query cache is
 * load-bearing (plan 04 review focus 2): after logout, back/forward
 * navigation must not resurrect cached admin data.
 */
export async function logout(queryClient: QueryClient): Promise<void> {
  try {
    await api<unknown>("/api/logout", { method: "POST" });
  } finally {
    queryClient.clear();
  }
  window.location.assign(`${APP_BASENAME}/login`);
}
