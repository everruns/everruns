# Multi-stage build for Next.js standalone output
#
# The builder stage is pinned to linux/amd64 because Next.js static page
# generation runs V8 JIT-compiled code that crashes under QEMU arm64
# user-mode emulation (SIGILL — V8 emits ARM64 instructions QEMU doesn't
# support). The standalone output is platform-independent JS, so building
# on amd64 and copying into the target-platform runtime image is safe.
FROM --platform=linux/amd64 node:26-alpine AS builder
WORKDIR /app

# Install pnpm directly — corepack isn't on PATH in some node:alpine variants.
# Version pinned to match `packageManager` in apps/ui/package.json.
RUN npm install -g pnpm@10.33.0

# Install dependencies (fail if pnpm-lock.yaml is out of sync with package.json).
# pnpm-workspace.yaml carries `overrides`/`onlyBuiltDependencies` (moved here from
# package.json); without it a frozen install fails with ERR_PNPM_LOCKFILE_CONFIG_MISMATCH.
COPY package.json pnpm-lock.yaml pnpm-workspace.yaml ./
COPY generative-ui/ ./generative-ui/
COPY workspace-ui/ ./workspace-ui/
# Authenticated v3 security backport is required by postinstall before build.
COPY scripts/patch-zod-v3.mjs scripts/zod-v3-compatibility.json scripts/
RUN pnpm install --frozen-lockfile

# Copy source and build
COPY . .
RUN pnpm run build

# Production image — uses the target platform (amd64 or arm64)
FROM node:26-alpine AS ui
WORKDIR /app

ENV NODE_ENV=production

# Create non-root user for security
RUN addgroup --system --gid 1001 nodejs && \
    adduser --system --uid 1001 nextjs

# Copy standalone build artifacts
COPY --from=builder /app/public ./public
COPY --from=builder --chown=nextjs:nodejs /app/.next/standalone ./
COPY --from=builder --chown=nextjs:nodejs /app/.next/static ./.next/static

# Note: Stage renamed from 'runner' to 'ui' for consistency with other images
USER nextjs

EXPOSE 9100

ENV PORT=9100
ENV HOSTNAME="0.0.0.0"

CMD ["node", "server.js"]
