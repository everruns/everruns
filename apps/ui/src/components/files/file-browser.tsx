"use client";
import { useConfirmation } from "@/components/ui/confirmation-provider";

import { useUiTranslations } from "@/providers/locale-provider";
import { useChatPageRows } from "@/components/chat-mode/page-view-state";
import { relativeFilePath } from "@/lib/path-utils";
import { useState, useCallback, useEffect, useRef, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { ScrollArea } from "@/components/ui/scroll-area";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  Plus,
  FolderPlus,
  Trash2,
  RefreshCw,
  Lock,
  FileCode,
  FileText,
  FileJson,
  Image,
  File,
  Loader2,
} from "lucide-react";
import {
  FileTree,
  FileTreeFolder,
  FileTreeFile,
  FileTreeActions,
  FileTreeName,
} from "@/components/ai-elements/file-tree";
import { useQuery } from "@tanstack/react-query";
import { joinPath } from "@/lib/api/session-files";
import { formatFileSize } from "@/lib/formatting";
import type { FileInfo } from "@/lib/api/types";
import type { FileSource } from "./file-source";
import { visibleFileRows } from "./visible-file-rows";

interface FileBrowserProps {
  /**
   * The filesystem to browse. A source without `writes` renders read-only: the
   * session detail page is a recording (EVE-854), and connected Knowledge files
   * belong to their source, so neither shows create or delete.
   */
  source: FileSource;
  onFileSelect?: (file: FileInfo) => void;
  selectedPath?: string;
  /** Increment to trigger a full refresh (e.g. after file upload) */
  refreshToken?: number;
  /** Extra status shown at the end of a file's row, such as a failed extraction. */
  decorateFile?: (file: FileInfo) => ReactNode;
  /** Shown when the root folder is empty. */
  emptyState?: ReactNode;
}

// Get file icon based on extension with muted colors matching app theme
function getFileIcon(filename: string) {
  const ext = filename.split(".").pop()?.toLowerCase();
  switch (ext) {
    case "ts":
    case "tsx":
    case "js":
    case "jsx":
    case "py":
    case "rs":
    case "go":
    case "java":
    case "c":
    case "cpp":
    case "h":
    case "hpp":
    case "rb":
    case "php":
    case "swift":
    case "kt":
    case "scala":
    case "sh":
    case "bash":
    case "zsh":
    case "css":
    case "scss":
    case "less":
    case "html":
    case "vue":
    case "svelte":
      return <FileCode className="size-4 text-sky-600 dark:text-sky-400" />;
    case "json":
    case "yaml":
    case "yml":
    case "toml":
    case "xml":
      return <FileJson className="size-4 text-amber-600 dark:text-amber-400" />;
    case "md":
    case "mdx":
    case "txt":
    case "csv":
      return <FileText className="size-4 text-muted-foreground" />;
    case "png":
    case "jpg":
    case "jpeg":
    case "gif":
    case "svg":
    case "webp":
    case "ico":
      return <Image className="size-4 text-violet-600 dark:text-violet-400" />;
    default:
      return <File className="size-4 text-muted-foreground" />;
  }
}

export function FileBrowser({
  source,
  onFileSelect,
  selectedPath,
  refreshToken,
  decorateFile,
  emptyState,
}: FileBrowserProps) {
  const requestConfirmation = useConfirmation();
  const ui = useUiTranslations();
  const root = source.root;
  const writes = source.writes;
  const [expandedPaths, setExpandedPaths] = useState<Set<string>>(new Set([root]));
  const [loadedDirs, setLoadedDirs] = useState<Map<string, FileInfo[]>>(new Map());
  const [isCreateFileOpen, setIsCreateFileOpen] = useState(false);
  const [isCreateDirOpen, setIsCreateDirOpen] = useState(false);
  const [newFileName, setNewFileName] = useState("");
  const [newDirName, setNewDirName] = useState("");
  const [newFileContent, setNewFileContent] = useState("");
  const [createPath, setCreatePath] = useState(root);

  // Load root directory
  const {
    data: rootFiles,
    isLoading,
    error: listError,
    refetch: refetchRoot,
  } = useQuery({
    queryKey: ["file-source", source.key, "list", root],
    queryFn: () => source.list(root),
    enabled: !!source.key,
  });
  const writable = !!writes;
  useChatPageRows("Visible files", visibleFileRows(root, loadedDirs, expandedPaths), {
    loading: isLoading,
    error: !!listError,
  });

  // Sync root files into loadedDirs when root data changes.
  useEffect(() => {
    if (!rootFiles) return;
    setLoadedDirs((prev) => {
      if (prev.get(root) === rootFiles) return prev;
      return new Map(prev).set(root, rootFiles);
    });
  }, [rootFiles, root]);

  // Auto-refresh when Files tab becomes active (component remounts on tab switch)
  useEffect(() => {
    refetchRoot();
  }, [refetchRoot]);

  const handleSelect = useCallback(
    (path: string) => {
      // Find the file info for this path
      for (const files of loadedDirs.values()) {
        const file = files.find((f) => f.path === path);
        if (file) {
          if (!file.is_directory) {
            onFileSelect?.(file);
          }
          return;
        }
      }
    },
    [loadedDirs, onFileSelect],
  );

  // Function to load a directory's contents
  const loadDirectory = useCallback(
    async (path: string) => {
      if (!source.key) return;
      try {
        const files = await source.list(path);
        setLoadedDirs((prev) => new Map(prev).set(path, files));
      } catch {
        // Error loading directory
      }
    },
    [source],
  );

  const handleExpandedChange = useCallback(
    (newExpanded: Set<string>) => {
      setExpandedPaths(newExpanded);

      // Load any newly expanded directories that haven't been loaded
      for (const path of newExpanded) {
        if (!loadedDirs.has(path) && path !== root) {
          loadDirectory(path);
        }
      }
    },
    [loadedDirs, loadDirectory, root],
  );

  const handleRefresh = useCallback(async () => {
    setLoadedDirs(new Map());
    // Await refetch and explicitly set data to handle React Query structural sharing
    // (if server returns identical data, rootFiles ref won't change and the useEffect won't fire)
    const { data } = await refetchRoot();
    if (data) {
      setLoadedDirs((prev) => new Map(prev).set(root, data));
    }
    // Reload expanded subdirectories
    for (const path of expandedPaths) {
      if (path !== root) {
        loadDirectory(path);
      }
    }
  }, [refetchRoot, expandedPaths, loadDirectory, root]);

  // External refresh trigger (e.g. after drag-and-drop upload)
  const prevRefreshToken = useRef(refreshToken);
  useEffect(() => {
    if (refreshToken !== undefined && refreshToken !== prevRefreshToken.current) {
      prevRefreshToken.current = refreshToken;
      handleRefresh();
    }
  }, [refreshToken, handleRefresh]);

  const handleCreateFile = async () => {
    if (!newFileName.trim() || !writes) return;

    try {
      await writes.createFile(joinPath(createPath, newFileName), newFileContent);
      setIsCreateFileOpen(false);
      setNewFileName("");
      setNewFileContent("");
      handleRefresh();
    } catch {
      // The dialog stays open so the name can be corrected.
    }
  };

  const handleCreateDir = async () => {
    if (!newDirName.trim() || !writes?.mkdir) return;

    try {
      await writes.mkdir(joinPath(createPath, newDirName));
      setIsCreateDirOpen(false);
      setNewDirName("");
      handleRefresh();
    } catch {
      // The dialog stays open so the name can be corrected.
    }
  };

  const handleDelete = async (file: FileInfo, e: React.MouseEvent) => {
    e.stopPropagation();
    if (!writes) return;
    if (
      !(await requestConfirmation(
        `Delete ${file.is_directory ? "directory" : "file"} "${file.name}"?`,
      ))
    ) {
      return;
    }

    try {
      await writes.remove(file.path, file.is_directory);
      handleRefresh();
    } catch {
      // The entry stays in the tree; refresh shows the current state.
    }
  };

  const openCreateFileDialog = (path: string) => {
    setCreatePath(path);
    setIsCreateFileOpen(true);
  };

  const openCreateDirDialog = (path: string) => {
    setCreatePath(path);
    setIsCreateDirOpen(true);
  };

  // Recursive component to render directory contents
  const renderDirectoryContents = (path: string, depth = 0) => {
    // Guard against runaway recursion (symlink cycles, self-referencing entries)
    if (depth > 50) {
      return null;
    }

    const files = loadedDirs.get(path);
    if (!files) {
      return null;
    }

    // Sort: directories first, then files, both alphabetically
    // Filter out entries that reference their own parent (prevents infinite recursion)
    const sortedFiles = [...files]
      .filter((f) => f.path !== path)
      .sort((a, b) => {
        if (a.is_directory !== b.is_directory) {
          return a.is_directory ? -1 : 1;
        }
        return a.name.localeCompare(b.name);
      });

    return sortedFiles.map((file) => {
      if (file.is_directory) {
        return (
          <FileTreeFolder
            key={file.id}
            path={file.path}
            name={file.name}
            actions={
              <FileTreeActions>
                {file.is_readonly && writable && <Lock className="size-3 text-muted-foreground" />}
                {writable && (
                  <Button
                    variant="ghost"
                    size="icon"
                    className="size-5"
                    onClick={(e) => {
                      e.stopPropagation();
                      openCreateFileDialog(file.path);
                    }}
                    title={ui("New file")}
                  >
                    <Plus className="size-3" />
                  </Button>
                )}
                {writable && writes?.mkdir && (
                  <Button
                    variant="ghost"
                    size="icon"
                    className="size-5"
                    onClick={(e) => {
                      e.stopPropagation();
                      openCreateDirDialog(file.path);
                    }}
                    title={ui("New folder")}
                  >
                    <FolderPlus className="size-3" />
                  </Button>
                )}
                {writable && !file.is_readonly && (
                  <Button
                    variant="ghost"
                    size="icon"
                    className="size-5"
                    onClick={(e) => handleDelete(file, e)}
                    title={ui("Delete")}
                  >
                    <Trash2 className="size-3 text-destructive" />
                  </Button>
                )}
              </FileTreeActions>
            }
          >
            {renderDirectoryContents(file.path, depth + 1)}
          </FileTreeFolder>
        );
      }

      return (
        <FileTreeFile key={file.id} path={file.path} name={file.name} icon={getFileIcon(file.name)}>
          {/* Spacer for alignment with folder chevrons */}
          <span className="size-3.5" />
          {getFileIcon(file.name)}
          <FileTreeName className="flex-1">{file.name}</FileTreeName>
          <FileTreeActions>
            {decorateFile?.(file)}
            {file.is_readonly && writable && <Lock className="size-3 text-muted-foreground" />}
            <span className="text-xs text-muted-foreground tabular-nums">
              {formatFileSize(file.size_bytes)}
            </span>
            {writable && !file.is_readonly && (
              <Button
                variant="ghost"
                size="icon"
                className="size-5"
                onClick={(e) => handleDelete(file, e)}
                title={ui("Delete")}
              >
                <Trash2 className="size-3 text-destructive" />
              </Button>
            )}
          </FileTreeActions>
        </FileTreeFile>
      );
    });
  };

  return (
    <div className="h-full flex flex-col">
      {/* Toolbar */}
      <div className="flex items-center justify-end gap-1 px-2 py-1.5 border-b bg-muted/30">
        <Button
          variant="ghost"
          size="sm"
          className="h-7 px-2 gap-1.5"
          onClick={handleRefresh}
          title={ui("Refresh")}
        >
          <RefreshCw className="size-3.5" />
          <span className="text-xs">{ui("Refresh")}</span>
        </Button>
        {writable && (
          <>
            {writes?.mkdir && (
              <Button
                variant="ghost"
                size="sm"
                className="h-7 px-2 gap-1.5"
                onClick={() => openCreateDirDialog(root)}
                title={ui("New folder")}
              >
                <FolderPlus className="size-3.5" />
                <span className="text-xs">{ui("Folder")}</span>
              </Button>
            )}
            <Button
              variant="ghost"
              size="sm"
              className="h-7 px-2 gap-1.5"
              onClick={() => openCreateFileDialog(root)}
              title={ui("New file")}
            >
              <Plus className="size-3.5" />
              <span className="text-xs">{ui("File")}</span>
            </Button>
          </>
        )}
      </div>

      {/* File Tree */}
      <ScrollArea className="flex-1 min-h-0">
        {isLoading ? (
          <div className="flex items-center justify-center py-8 text-muted-foreground">
            <Loader2 className="size-4 animate-spin mr-2" />
            <span className="text-sm">{ui("Loading files...")}</span>
          </div>
        ) : !rootFiles?.length ? (
          (emptyState ?? (
            <div className="flex flex-col items-center justify-center py-12 text-muted-foreground">
              <File className="size-8 mb-2 opacity-40" />
              <p className="text-sm">{ui("No files yet")}</p>
              <p className="text-xs mt-1">{ui("Create a file or folder to get started")}</p>
            </div>
          ))
        ) : (
          <FileTree
            expanded={expandedPaths}
            selectedPath={selectedPath}
            onSelect={handleSelect}
            onExpandedChange={handleExpandedChange}
          >
            {renderDirectoryContents(root)}
          </FileTree>
        )}
      </ScrollArea>

      {/* Create File Dialog */}
      <Dialog open={writable && isCreateFileOpen} onOpenChange={setIsCreateFileOpen}>
        <DialogContent chatProtected="Create file">
          <DialogHeader>
            <DialogTitle>{ui("Create File")}</DialogTitle>
            <DialogDescription>
              {ui("Create a new file in")}{" "}
              <code className="text-xs bg-muted px-1 py-0.5">
                {relativeFilePath(createPath) || "."}
              </code>
            </DialogDescription>
          </DialogHeader>
          <div className="space-y-4">
            <Input
              placeholder={ui("filename.txt")}
              value={newFileName}
              onChange={(e) => setNewFileName(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && handleCreateFile()}
              className="font-mono"
            />
            <textarea
              className="w-full h-32 p-2 text-sm border font-mono bg-background resize-none"
              placeholder={ui("File content (optional)")}
              value={newFileContent}
              onChange={(e) => setNewFileContent(e.target.value)}
              aria-label={ui("File content (optional)")}
            />
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setIsCreateFileOpen(false)}>
              {ui("Cancel")}
            </Button>
            <Button onClick={handleCreateFile} disabled={!newFileName.trim()}>
              {ui("Create")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      {/* Create Directory Dialog */}
      <Dialog open={writable && isCreateDirOpen} onOpenChange={setIsCreateDirOpen}>
        <DialogContent chatProtected="Create folder">
          <DialogHeader>
            <DialogTitle>{ui("Create Folder")}</DialogTitle>
            <DialogDescription>
              {ui("Create a new folder in")}{" "}
              <code className="text-xs bg-muted px-1 py-0.5">
                {relativeFilePath(createPath) || "."}
              </code>
            </DialogDescription>
          </DialogHeader>
          <Input
            placeholder={ui("folder-name")}
            value={newDirName}
            onChange={(e) => setNewDirName(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && handleCreateDir()}
            className="font-mono"
          />
          <DialogFooter>
            <Button variant="outline" onClick={() => setIsCreateDirOpen(false)}>
              {ui("Cancel")}
            </Button>
            <Button onClick={handleCreateDir} disabled={!newDirName.trim()}>
              {ui("Create")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
