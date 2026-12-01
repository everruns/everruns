"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { cn } from "./utils";

export interface ComposerAutocompleteItem {
  id: string;
}

export interface ComposerAutocompleteProps<T extends ComposerAutocompleteItem> {
  id: string;
  inputRef: React.RefObject<HTMLTextAreaElement | null>;
  emptyMessage: string;
  items: T[];
  label: string;
  onDismiss: () => void;
  onSelect: (item: T) => void;
  renderItem: (item: T) => React.ReactNode;
  visible: boolean;
}

export function ComposerAutocomplete<T extends ComposerAutocompleteItem>(
  props: ComposerAutocompleteProps<T>,
) {
  // A new option set starts at its first item. Unmounting a dismissed list also
  // releases its keyboard handler and active descendant before another opens.
  if (!props.visible) return null;
  return <AutocompleteOptions key={props.items.map((item) => item.id).join("\0")} {...props} />;
}

function AutocompleteOptions<T extends ComposerAutocompleteItem>({
  id,
  inputRef,
  emptyMessage,
  items,
  label,
  onDismiss,
  onSelect,
  renderItem,
  visible,
}: ComposerAutocompleteProps<T>) {
  const [selectedIndex, setSelectedIndex] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!listRef.current || items.length === 0) return;
    const options = listRef.current.querySelectorAll("[role='option']");
    options[selectedIndex]?.scrollIntoView({ block: "nearest" });
  }, [items.length, selectedIndex]);

  useEffect(() => {
    const input = inputRef.current;
    if (!visible || !input || !items[selectedIndex]) return;
    input.setAttribute("aria-activedescendant", `${id}-${items[selectedIndex].id}`);
    return () => input.removeAttribute("aria-activedescendant");
  }, [id, inputRef, items, selectedIndex, visible]);

  const handleKeyDown = useCallback(
    (event: KeyboardEvent) => {
      if (!visible || event.target !== inputRef.current || event.isComposing) return;

      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onDismiss();
        return;
      }

      if (items.length === 0) return;
      if (event.key === "ArrowDown") {
        event.preventDefault();
        event.stopPropagation();
        setSelectedIndex((index) => (index + 1) % items.length);
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        event.stopPropagation();
        setSelectedIndex((index) => (index - 1 + items.length) % items.length);
      } else if (event.key === "Enter" || event.key === "Tab") {
        event.preventDefault();
        event.stopPropagation();
        onSelect(items[selectedIndex]);
      }
    },
    [inputRef, items, onDismiss, onSelect, selectedIndex, visible],
  );

  useEffect(() => {
    if (!visible) return;
    document.addEventListener("keydown", handleKeyDown, true);
    return () => document.removeEventListener("keydown", handleKeyDown, true);
  }, [handleKeyDown, visible]);

  if (!visible) return null;

  return (
    <div ref={listRef} id={id} role="listbox" aria-label={label} className="er-composer-options">
      {items.length === 0 ? (
        <div role="status" className="er-composer-empty">
          {emptyMessage}
        </div>
      ) : (
        items.map((item, index) => (
          <button
            key={item.id}
            id={`${id}-${item.id}`}
            type="button"
            role="option"
            aria-selected={index === selectedIndex}
            className={cn("er-composer-option", index === selectedIndex && "er-selected")}
            onMouseEnter={() => setSelectedIndex(index)}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => onSelect(item)}
          >
            {renderItem(item)}
          </button>
        ))
      )}
    </div>
  );
}
