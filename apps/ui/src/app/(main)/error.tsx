"use client";

import { useUiTranslations } from "@/providers/locale-provider";
import { useEffect } from "react";
import { reportClientError } from "@/lib/api/client-errors";
import { useRouter } from "next/navigation";
import { AlertTriangle } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { usePageTitle } from "@/hooks";

export default function MainError({
  error,
  reset,
}: {
  error: Error & { digest?: string };
  reset: () => void;
}) {
  const ui = useUiTranslations();
  usePageTitle(ui("Something went wrong"));
  const router = useRouter();

  useEffect(() => {
    console.error("Unhandled error:", error);
    reportClientError(error, { boundary: "page" });
  }, [error]);

  return (
    <div className="flex min-h-screen items-center justify-center bg-background px-4">
      <Card className="w-full max-w-lg">
        <CardHeader className="items-center text-center">
          <div className="flex h-12 w-12 items-center justify-center rounded-full bg-muted">
            <AlertTriangle className="h-6 w-6 text-destructive" />
          </div>
          <CardTitle>{ui("Something went wrong")}</CardTitle>
          <CardDescription>
            {ui(
              "An unexpected error occurred. Your work is safe. Try again or return to the dashboard.",
            )}
          </CardDescription>
        </CardHeader>
        <CardContent className="flex justify-center gap-3">
          <Button variant="outline" onClick={() => router.push("/chats")}>
            {ui("Dashboard")}
          </Button>
          <Button onClick={reset}>{ui("Try again")}</Button>
        </CardContent>
      </Card>
    </div>
  );
}
