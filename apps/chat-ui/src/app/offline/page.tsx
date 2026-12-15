import { OfflineReader } from "../../components/offline-reader";

// Public shell only. Private history is read locally after hydration.
export default function OfflinePage() {
  return <OfflineReader />;
}
