import { Suspense, type ReactNode } from "react";
import { IdentitiesShell } from "./identities-shell";

export default function IdentitiesTabsLayout({ children }: { children: ReactNode }) {
  return (
    <Suspense>
      <IdentitiesShell>{children}</IdentitiesShell>
    </Suspense>
  );
}
