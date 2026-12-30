"use client";

// The facts on a permission card. Blocks are data the platform and the
// capability wrote; everything is drawn as text so nothing in them can look
// like a control of the card.

import { ApprovalDisplayText } from "./approval-display-text";
import { cn } from "@/lib/utils";
import type { PermissionDetail } from "@/lib/api/permissions";

export function FactRows({ rows }: { rows: Array<{ label: string; value: string }> }) {
  if (rows.length === 0) return null;
  return (
    <dl className="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-4 gap-y-1.5 text-sm sm:grid-cols-[8.5rem_minmax(0,1fr)]">
      {rows.map((row, index) => (
        <div key={index} className="contents">
          <dt className="text-muted-foreground">
            <ApprovalDisplayText>{row.label}</ApprovalDisplayText>
          </dt>
          <dd className="break-words text-foreground">
            <ApprovalDisplayText>{row.value}</ApprovalDisplayText>
          </dd>
        </div>
      ))}
    </dl>
  );
}

function DiffLines({ diff }: { diff: string }) {
  return (
    <pre className="max-h-64 overflow-auto border font-mono text-xs">
      {diff.split("\n").map((line, index) => (
        <div
          key={index}
          className={cn(
            "px-3 py-0.5",
            line.startsWith("+") && "bg-success/10",
            line.startsWith("-") && "bg-destructive/10",
          )}
        >
          <ApprovalDisplayText>{line || " "}</ApprovalDisplayText>
        </div>
      ))}
    </pre>
  );
}

function Detail({ detail }: { detail: PermissionDetail }) {
  switch (detail.type) {
    case "fields":
      return <FactRows rows={detail.fields} />;
    case "text":
      return (
        <p className="whitespace-pre-wrap text-sm">
          <ApprovalDisplayText>{detail.text}</ApprovalDisplayText>
        </p>
      );
    case "list":
      return (
        <div className="space-y-1 text-sm">
          {detail.title && (
            <p className="text-muted-foreground">
              <ApprovalDisplayText>{detail.title}</ApprovalDisplayText>
            </p>
          )}
          <ul className="list-disc pl-5">
            {detail.items.map((item, index) => (
              <li key={index}>
                <ApprovalDisplayText>{item}</ApprovalDisplayText>
              </li>
            ))}
          </ul>
        </div>
      );
    case "table":
      return (
        <div className="max-h-64 overflow-auto border">
          <table className="w-full text-left text-xs">
            <thead className="bg-muted/50 text-muted-foreground">
              <tr>
                {detail.columns.map((column, index) => (
                  <th key={index} className="px-2 py-1 font-medium">
                    <ApprovalDisplayText>{column}</ApprovalDisplayText>
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {detail.rows.map((row, index) => (
                <tr key={index} className="border-t">
                  {row.map((cell, cellIndex) => (
                    <td key={cellIndex} className="px-2 py-1">
                      <ApprovalDisplayText>{cell}</ApprovalDisplayText>
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "diff":
      return (
        <div className="space-y-1">
          {detail.path && (
            <p className="font-mono text-xs text-muted-foreground">
              <ApprovalDisplayText>{detail.path}</ApprovalDisplayText>
            </p>
          )}
          <DiffLines diff={detail.diff} />
        </div>
      );
    case "file":
      return (
        <p className="font-mono text-xs">
          <ApprovalDisplayText>{detail.name || detail.path}</ApprovalDisplayText>
        </p>
      );
    // Links open only over https, and always show where they lead. An image is
    // offered as a link: loading it would tell its host the card was opened.
    case "image":
    case "link": {
      if (!detail.url.startsWith("https://")) return null;
      return (
        <p className="break-all text-sm">
          <a
            href={detail.url}
            target="_blank"
            rel="noopener noreferrer"
            className="underline underline-offset-2"
          >
            <ApprovalDisplayText>
              {detail.type === "link" ? detail.label : detail.alt}
            </ApprovalDisplayText>
          </a>{" "}
          <span className="text-xs text-muted-foreground">
            <ApprovalDisplayText>{detail.url}</ApprovalDisplayText>
          </span>
        </p>
      );
    }
  }
}

export function PermissionDetails({ details }: { details: PermissionDetail[] }) {
  return details.map((detail, index) => <Detail key={index} detail={detail} />);
}
