"use client";

import { useCallback, useEffect, useState } from "react";
import { useParams, useRouter } from "next/navigation";
import Link from "next/link";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { AlertCircle, Loader2 } from "lucide-react";
import { eventsApi, ApiError } from "@/lib/api";

/**
 * Deep-link target for notifications (e.g. Automotics Slack alerts) that only
 * carry the SDK-provided client `event_id`. Resolves it to its issue/project
 * and redirects to the issue detail page.
 */
export default function EventRedirectPage() {
  const params = useParams();
  const router = useRouter();
  const eventId = Array.isArray(params.eventId) ? (params.eventId[0] ?? "") : (params.eventId ?? "");

  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  const resolve = useCallback(async () => {
    setError(null);
    try {
      const { data } = await eventsApi.resolve(eventId);
      router.replace(`/dashboard/issues/${data.issue_id}?project=${data.project_id}`);
    } catch (err) {
      if (err instanceof ApiError && err.status === 404) {
        setError("This event was not found. It may still be processing, or it belongs to another organization.");
      } else {
        setError("Failed to look up this event. Please try again.");
      }
    }
  }, [eventId, router]);

  useEffect(() => {
    resolve();
  }, [resolve, attempt]);

  if (!error) {
    return (
      <div className="flex flex-col items-center justify-center min-h-[400px] gap-4">
        <Loader2 className="h-8 w-8 animate-spin text-muted-foreground" />
        <p className="text-body-sm text-muted-foreground">Looking up event…</p>
      </div>
    );
  }

  return (
    <div role="alert" className="flex flex-col items-center justify-center min-h-[400px] space-y-4 animate-fade-in-up">
      <AlertCircle aria-hidden="true" className="h-12 w-12 text-destructive" />
      <h2 className="font-display text-heading-md">Event not found</h2>
      <Card className="bg-surface-2 border border-border-subtle max-w-md">
        <CardContent className="flex flex-col items-center justify-center py-6 gap-4">
          <p className="text-sm text-muted-foreground text-center">{error}</p>
          <div className="flex items-center gap-2">
            <Button variant="outline" size="sm" onClick={() => setAttempt((a) => a + 1)}>
              Retry
            </Button>
            <Link href="/dashboard">
              <Button size="sm">Back to Dashboard</Button>
            </Link>
          </div>
        </CardContent>
      </Card>
    </div>
  );
}
