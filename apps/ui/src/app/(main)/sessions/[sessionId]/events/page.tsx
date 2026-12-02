"use client";

import { useUiTranslations, useLocale } from "@/providers/locale-provider";
import { useChatPageFilters } from "@/components/chat-mode/page-view-state";

import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { Activity, Copy, Check, RefreshCw, ChevronLeft, ChevronRight, Eye } from "lucide-react";
import { useState, useMemo, useEffect, useRef } from "react";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { useSessionContext } from "../session-context";
import { EventFilter } from "@/components/events/event-filter";
import { RawEventPreview } from "@/components/events/raw-event-preview";
import { DEFAULT_EXCLUDED_EVENTS } from "@/lib/api/events";
import { LlmHistoryViewer } from "@/components/llm/llm-history-viewer";
import { useGenerationWithPrompt } from "@/hooks/use-session-trace";
import type { LlmGenerationData, Event as SessionEvent } from "@/lib/api/types";
import { Dialog, DialogContent, DialogHeader, DialogTitle } from "@/components/ui/dialog";

const EVENTS_PER_PAGE = 50;

/** A model call with its prompt, which the event keeps in the session's
 * request store and is fetched when the call is opened. */
function GenerationDetail({ sessionId, event }: { sessionId: string; event: SessionEvent }) {
  const generation = useMemo(
    () => ({ sequence: event.sequence, data: event.data as LlmGenerationData }),
    [event],
  );
  const { data, loading } = useGenerationWithPrompt(sessionId, generation);
  if (loading || !data) {
    return <Skeleton className="h-64 w-full" />;
  }
  return <LlmHistoryViewer data={data} eventId={event.id} timestamp={event.ts} />;
}

function CopyButton({ data }: { data: unknown }) {
  const ui = useUiTranslations();
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(JSON.stringify(data, null, 2));
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch (err) {
      console.error("Failed to copy:", err);
    }
  };

  return (
    <Button variant="ghost" size="sm" onClick={handleCopy} className="h-6 px-2 text-xs">
      {copied ? (
        <>
          <Check className="w-3 h-3 mr-1" />
          {ui("Copied")}
        </>
      ) : (
        <>
          <Copy className="w-3 h-3 mr-1" />
          {ui("Copy")}
        </>
      )}
    </Button>
  );
}

export default function EventsPage() {
  const { displayLocale } = useLocale();

  const ui = useUiTranslations();
  const { events, eventsLoading, sessionId } = useSessionContext();
  const [currentPage, setCurrentPage] = useState(1);
  useChatPageFilters({ page: currentPage });
  const [hasNewEvents, setHasNewEvents] = useState(false);
  const [hideDeltaEvents, setHideDeltaEvents] = useState(true);
  const [onlyLlmGeneration, setOnlyLlmGeneration] = useState(false);
  const [selectedGeneration, setSelectedGeneration] = useState<SessionEvent | null>(null);
  const lastKnownCountRef = useRef(0);

  // Filter events based on active filters
  const filteredEvents = useMemo(() => {
    if (!events) return [];
    if (onlyLlmGeneration) return events.filter((e) => e.type === "llm.generation");
    if (!hideDeltaEvents) return events;
    return events.filter((e) => !DEFAULT_EXCLUDED_EVENTS.includes(e.type));
  }, [events, hideDeltaEvents, onlyLlmGeneration]);

  // Sort events by sequence descending (newest first)
  const sortedEvents = useMemo(() => {
    return [...filteredEvents].sort((a, b) => (b.sequence ?? 0) - (a.sequence ?? 0));
  }, [filteredEvents]);

  // Calculate pagination
  const totalEvents = sortedEvents.length;
  const totalPages = Math.ceil(totalEvents / EVENTS_PER_PAGE);
  const startIndex = (currentPage - 1) * EVENTS_PER_PAGE;
  const endIndex = startIndex + EVENTS_PER_PAGE;
  const paginatedEvents = sortedEvents.slice(startIndex, endIndex);

  // Track new events arriving while viewing the list
  useEffect(() => {
    if (!filteredEvents) return;

    const currentCount = filteredEvents.length;

    // Initialize on first load
    if (lastKnownCountRef.current === 0) {
      lastKnownCountRef.current = currentCount;
      return;
    }

    // New events arrived while user is viewing
    if (currentCount > lastKnownCountRef.current && currentPage === 1) {
      // If on first page, auto-update the count (they'll see new events)
      lastKnownCountRef.current = currentCount;
    } else if (currentCount > lastKnownCountRef.current) {
      // If on a different page, show refresh button
      setHasNewEvents(true);
    }
  }, [filteredEvents, currentPage]);

  // Reset to page 1 when session changes
  useEffect(() => {
    setCurrentPage(1);
    setHasNewEvents(false);
    lastKnownCountRef.current = 0;
  }, [sessionId]);

  // Reset to page 1 when filter changes
  useEffect(() => {
    setCurrentPage(1);
    lastKnownCountRef.current = filteredEvents.length;
  }, [hideDeltaEvents, onlyLlmGeneration, filteredEvents.length]);

  const handleRefresh = () => {
    setCurrentPage(1);
    setHasNewEvents(false);
    lastKnownCountRef.current = filteredEvents.length;
  };

  const handlePageChange = (page: number) => {
    setCurrentPage(page);
  };

  return (
    <div className="flex-1 overflow-y-auto p-4">
      {eventsLoading ? (
        <div className="space-y-2">
          <Skeleton className="h-8 w-full" />
          <Skeleton className="h-8 w-full" />
          <Skeleton className="h-8 w-full" />
        </div>
      ) : events?.length === 0 ? (
        <div className="flex flex-col items-center justify-center h-full text-center text-muted-foreground">
          <Activity className="w-12 h-12 mb-4 opacity-50" />
          <p className="text-lg font-medium">{ui("No events yet")}</p>
          <p className="text-sm">{ui("Events will appear here as the session runs")}</p>
        </div>
      ) : (
        <div className="space-y-4">
          {/* Header with filter, refresh button and pagination info */}
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-2">
              <EventFilter
                hideDeltaEvents={hideDeltaEvents}
                onHideDeltaEventsChange={setHideDeltaEvents}
                onlyLlmGeneration={onlyLlmGeneration}
                onOnlyLlmGenerationChange={setOnlyLlmGeneration}
              />
              {hasNewEvents && (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={handleRefresh}
                  className="gap-1.5 text-primary border-primary hover:bg-primary/10"
                >
                  <RefreshCw className="w-3.5 h-3.5" />
                  {ui("New events available")}
                </Button>
              )}
            </div>
            <div className="text-sm text-muted-foreground">
              {ui("Showing")} {startIndex + 1}-{Math.min(endIndex, totalEvents)} {ui("of")}{" "}
              {totalEvents} {ui("events")}
            </div>
          </div>

          {/* Events table */}
          <div className="border">
            <Table>
              <TableHeader>
                <TableRow>
                  <TableHead className="w-[80px]">{ui("Seq")}</TableHead>
                  <TableHead className="w-[180px]">{ui("Type")}</TableHead>
                  <TableHead className="w-[200px]">{ui("Timestamp")}</TableHead>
                  <TableHead>{ui("Raw event")}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {paginatedEvents.map((event) => (
                  <TableRow key={event.id} className="align-top">
                    <TableCell className="font-mono text-xs">{event.sequence}</TableCell>
                    <TableCell>
                      <Badge variant="outline" className="font-mono text-xs">
                        {event.type}
                      </Badge>
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">
                      {new Date(event.ts).toLocaleString(displayLocale)}
                    </TableCell>
                    <TableCell className="font-mono text-xs">
                      <div className="relative">
                        <div className="absolute right-0 top-0 z-10 flex items-center gap-1 bg-background/80 backdrop-blur-sm rounded px-1">
                          {event.type === "llm.generation" && (
                            <Button
                              variant="ghost"
                              size="sm"
                              className="h-6 px-2 text-xs"
                              onClick={() => setSelectedGeneration(event)}
                            >
                              <Eye className="w-3 h-3 mr-1" />
                              {ui("View")}
                            </Button>
                          )}
                          <CopyButton data={event} />
                        </div>
                        <RawEventPreview event={event} />
                      </div>
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>

          {/* Pagination controls */}
          {totalPages > 1 && (
            <div className="flex items-center justify-center gap-2">
              <Button
                variant="outline"
                size="icon-sm"
                onClick={() => handlePageChange(currentPage - 1)}
                disabled={currentPage === 1}
                aria-label={ui("Previous page")}
              >
                <ChevronLeft className="size-4" />
              </Button>
              <div className="flex items-center gap-1">
                {/* Show page numbers with ellipsis for large page counts */}
                {Array.from({ length: totalPages }, (_, i) => i + 1)
                  .filter((page) => {
                    // Always show first, last, and pages around current
                    if (page === 1 || page === totalPages) return true;
                    if (Math.abs(page - currentPage) <= 1) return true;
                    return false;
                  })
                  .map((page, idx, arr) => (
                    <span key={page} className="flex items-center">
                      {idx > 0 && arr[idx - 1] !== page - 1 && (
                        <span className="px-2 text-muted-foreground">...</span>
                      )}
                      <Button
                        variant={currentPage === page ? "default" : "outline"}
                        size="icon-sm"
                        onClick={() => handlePageChange(page)}
                        aria-label={ui("Page {value0}", { value0: page })}
                        aria-current={currentPage === page ? "page" : undefined}
                      >
                        {page}
                      </Button>
                    </span>
                  ))}
              </div>
              <Button
                variant="outline"
                size="icon-sm"
                onClick={() => handlePageChange(currentPage + 1)}
                disabled={currentPage === totalPages}
                aria-label={ui("Next page")}
              >
                <ChevronRight className="size-4" />
              </Button>
            </div>
          )}
        </div>
      )}

      {/* LLM Generation detail dialog */}
      <Dialog
        open={selectedGeneration !== null}
        onOpenChange={(open) => {
          if (!open) setSelectedGeneration(null);
        }}
      >
        <DialogContent className="sm:max-w-4xl max-h-[90vh] flex flex-col overflow-hidden">
          <DialogHeader className="shrink-0">
            <DialogTitle>{ui("LLM Generation Details")}</DialogTitle>
          </DialogHeader>
          {selectedGeneration && (
            <div className="flex-1 min-h-0 overflow-y-auto">
              <GenerationDetail sessionId={sessionId} event={selectedGeneration} />
            </div>
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}
