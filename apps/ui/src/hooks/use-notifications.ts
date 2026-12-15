import { useQuery } from "@tanstack/react-query";
import { listNotifications } from "@/lib/api/notifications";
import { queryKeys } from "@/lib/query-keys";

export function useNotifications(enabled: boolean = true) {
  return useQuery({
    queryKey: queryKeys.notifications.list(),
    queryFn: () => listNotifications(),
    enabled,
    staleTime: 60 * 1000,
  });
}
