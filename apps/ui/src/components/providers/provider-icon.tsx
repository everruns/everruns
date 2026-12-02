import { ProviderIcon as FacetProviderIcon } from "@/components/icons/facet-icons";
import { Scale } from "lucide-react";
import type { DriverId } from "@/lib/api/types";
import { cn } from "@/lib/utils";

function OpenAiIcon({ size }: { size: number }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
    >
      <path
        d="M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364l2.0201-1.1638a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.4043-.6813zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z"
        fill="currentColor"
      />
    </svg>
  );
}

function OpenRouterIcon({ size }: { size: number }) {
  // OpenRouter logo from lobe-icons (https://github.com/lobehub/lobe-icons), MIT License.
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      width={size}
      height={size}
      xmlns="http://www.w3.org/2000/svg"
    >
      <path
        fillRule="evenodd"
        d="M16.804 1.957l7.22 4.105v.087L16.73 10.21l.017-2.117-.821-.03c-1.059-.028-1.611.002-2.268.11-1.064.175-2.038.577-3.147 1.352L8.345 11.03c-.284.195-.495.336-.68.455l-.515.322-.397.234.385.23.53.338c.476.314 1.17.796 2.701 1.866 1.11.775 2.083 1.177 3.147 1.352l.3.045c.694.091 1.375.094 2.825.033l.022-2.159 7.22 4.105v.087L16.589 22l.014-1.862-.635.022c-1.386.042-2.137.002-3.138-.162-1.694-.28-3.26-.926-4.881-2.059l-2.158-1.5a21.997 21.997 0 00-.755-.498l-.467-.28a55.927 55.927 0 00-.76-.43C2.908 14.73.563 14.116 0 14.116V9.888l.14.004c.564-.007 2.91-.622 3.809-1.124l1.016-.58.438-.274c.428-.28 1.072-.726 2.686-1.853 1.621-1.133 3.186-1.78 4.881-2.059 1.152-.19 1.974-.213 3.814-.138l.02-1.907z"
      />
    </svg>
  );
}

function AnthropicIcon({ size }: { size: number }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
    >
      <path
        d="M17.304 3h-3.437l5.73 18h3.437L17.304 3zM6.696 3l-5.73 18H4.43l1.307-4.26h5.905L12.95 21h3.466L10.696 3H6.696zm.64 10.74L9.2 7.895l1.864 5.845H7.336z"
        fill="currentColor"
      />
    </svg>
  );
}

function GeminiIcon({ size }: { size: number }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 24 24"
      fill="currentColor"
      width={size}
      height={size}
    >
      <path d="M12 0C12 6.627 6.627 12 0 12c6.627 0 12 5.373 12 12 0-6.627 5.373-12 12-12-6.627 0-12-5.373-12-12z" />
    </svg>
  );
}

function AzureOpenAiIcon({ size }: { size: number }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
    >
      <path
        d="M13.05 4.24L6.56 18.05L2 18.22L7.68 7.32L13.05 4.24ZM14.15 5.56L16.65 10.25L12.38 18.04L22 18.25L14.15 5.56Z"
        fill="currentColor"
      />
    </svg>
  );
}

export function AwsBedrockIcon({ size }: { size: number }) {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      xmlns="http://www.w3.org/2000/svg"
      width={size}
      height={size}
    >
      <path
        d="M12 2L2 7l10 5 10-5-10-5zM2 17l10 5 10-5M2 12l10 5 10-5"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function MicrosoftIcon({ size }: { size: number }) {
  // Microsoft's four-square mark, rendered monochrome with a gap.
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="currentColor"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M2 2h9.2v9.2H2zM12.8 2H22v9.2h-9.2zM2 12.8h9.2V22H2zM12.8 12.8H22V22h-9.2z" />
    </svg>
  );
}

function FireworksIcon({ size }: { size: number }) {
  // Stylized firework burst rendered monochrome.
  return (
    <svg
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      strokeWidth="1.6"
      strokeLinecap="round"
      xmlns="http://www.w3.org/2000/svg"
    >
      <circle cx="12" cy="12" r="1.6" fill="currentColor" stroke="none" />
      <path d="M12 2.5V6M12 18v3.5M2.5 12H6M18 12h3.5M5.2 5.2l2.5 2.5M16.3 16.3l2.5 2.5M18.8 5.2l-2.5 2.5M7.7 16.3l-2.5 2.5" />
    </svg>
  );
}

function MetaIcon({ size }: { size: number }) {
  // Official Meta loop geometry from Meta's brand-resource SVG, rendered
  // monochrome with currentColor to match the provider picker.
  // https://about.meta.com/brand/resources/brand-guidelines/logos
  return (
    <svg
      viewBox="0 11.34 14.004 9.32"
      width={size}
      height={size}
      fill="currentColor"
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M10.0469 11.3486C8.90014 11.3486 8.00191 12.2136 7.18978 13.3056C6.07237 11.8848 5.13892 11.3486 4.02346 11.3486C1.74559 11.3486 0 14.3134 0 17.4504C0 19.4073 0.949114 20.6519 2.54402 20.6519C3.68882 20.6519 4.51269 20.1118 5.97648 17.5521L7.00779 15.7322C7.15456 15.9709 7.30916 16.2253 7.47158 16.5012L8.15847 17.6558C9.49506 19.8926 10.2406 20.6519 11.5909 20.6519C13.1408 20.6519 14.0038 19.3975 14.0038 17.3916C13.9999 14.1079 12.2152 11.3486 10.0469 11.3486ZM4.85712 16.8594C3.66926 18.7204 3.2583 19.1314 2.59881 19.1314C1.93932 19.1314 1.51467 18.5443 1.51467 17.4699C1.51467 15.1921 2.64969 12.8633 4.00389 12.8633C4.73578 12.8633 5.34831 13.286 6.28764 14.6245C5.39723 16.0003 4.85712 16.8594 4.85712 16.8594ZM9.33654 16.6265L8.51463 15.2566C8.2935 14.8946 8.08019 14.5639 7.87471 14.2586C8.61443 13.1177 9.22499 12.5482 9.95102 12.5482C11.4579 12.5482 12.6653 14.7694 12.6653 17.4954C12.6653 18.5345 12.3248 19.1372 11.6183 19.1372C10.9432 19.1314 10.6203 18.6911 9.33654 16.6265Z" />
      <path d="M8.51465 15.2566C6.7358 12.3623 5.55185 11.3428 4.02348 11.3428L4.00391 12.8633C5.0039 12.8633 5.78081 13.6461 7.46768 16.4954L7.57141 16.6676L8.51465 15.2566Z" />
    </svg>
  );
}

function CloudflareIcon({ size }: { size: number }) {
  // Cloudflare mark from simple-icons (https://simpleicons.org), CC0.
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      width={size}
      height={size}
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M16.5088 16.8447c.1475-.5068.0908-.9707-.1553-1.3154-.2246-.3164-.6045-.499-1.0615-.5205l-8.6592-.1123a.1559.1559 0 0 1-.1333-.0713c-.0283-.042-.0351-.0986-.021-.1553.0278-.084.1123-.1484.2036-.1562l8.7359-.1123c1.0351-.0489 2.1601-.8868 2.5537-1.9136l.499-1.3013c.0215-.0561.0293-.1128.0147-.168-.5625-2.5463-2.835-4.4453-5.5499-4.4453-2.5039 0-4.6284 1.6177-5.3876 3.8614-.4927-.3658-1.1187-.5625-1.794-.499-1.2026.119-2.1665 1.083-2.2861 2.2856-.0283.31-.0069.6128.0635.894C1.5683 13.171 0 14.7754 0 16.752c0 .1748.0142.3515.0352.5273.0141.083.0844.1475.1689.1475h15.9814c.0909 0 .1758-.0645.2032-.1553l.12-.4268zm2.7568-5.5634c-.0771 0-.1611 0-.2383.0112-.0566 0-.1054.0415-.127.0976l-.3378 1.1744c-.1475.5068-.0918.9707.1543 1.3164.2256.3164.6055.498 1.0625.5195l1.8437.1133c.0557 0 .1055.0263.1329.0703.0283.043.0351.1074.0214.1562-.0283.084-.1132.1485-.204.1553l-1.921.1123c-1.041.0488-2.1582.8867-2.5527 1.914l-.1406.3585c-.0283.0713.0215.1416.0986.1416h6.5977c.0771 0 .1474-.0489.169-.126.1122-.4082.1757-.837.1757-1.2803 0-2.6025-2.125-4.727-4.7344-4.727" />
    </svg>
  );
}

function MistralIcon({ size }: { size: number }) {
  // Mistral AI mark from simple-icons (https://simpleicons.org), CC0.
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      width={size}
      height={size}
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="M17.143 3.429v3.428h-3.429v3.429h-3.428V6.857H6.857V3.43H3.43v13.714H0v3.428h10.286v-3.428H6.857v-3.429h3.429v3.429h3.429v-3.429h3.428v3.429h-3.428v3.428H24v-3.428h-3.43V3.429z" />
    </svg>
  );
}

function VercelIcon({ size }: { size: number }) {
  // Vercel mark from simple-icons (https://simpleicons.org), CC0.
  return (
    <svg
      viewBox="0 0 24 24"
      fill="currentColor"
      width={size}
      height={size}
      xmlns="http://www.w3.org/2000/svg"
    >
      <path d="m12 1.608 12 20.784H0Z" />
    </svg>
  );
}

const PROVIDER_ICON_COMPONENTS: Record<DriverId, React.ComponentType<{ size: number }>> = {
  openai: OpenAiIcon,
  chatgpt: OpenAiIcon,
  "openai-codex": OpenAiIcon,
  openrouter: OpenRouterIcon,
  typesafe: ({ size }) => <Scale size={size} />,
  azure_openai: AzureOpenAiIcon,
  openai_completions: OpenAiIcon,
  anthropic: AnthropicIcon,
  gemini: GeminiIcon,
  bedrock: AwsBedrockIcon,
  mai: MicrosoftIcon,
  fireworks: FireworksIcon,
  meta: MetaIcon,
  mistral: MistralIcon,
  cloudflare: CloudflareIcon,
  vercel: VercelIcon,
};

const PROVIDER_LABELS: Record<DriverId, string> = {
  openai: "OpenAI (Responses)",
  chatgpt: "ChatGPT Plan",
  "openai-codex": "Codex",
  openrouter: "OpenRouter",
  typesafe: "TypeSafe",
  azure_openai: "Azure OpenAI",
  openai_completions: "OpenAI (Completions)",
  anthropic: "Anthropic",
  gemini: "Google Gemini",
  bedrock: "AWS Bedrock",
  mai: "Microsoft MAI",
  fireworks: "Fireworks AI",
  meta: "Meta",
  mistral: "Mistral AI",
  cloudflare: "Cloudflare AI Gateway",
  vercel: "Vercel AI Gateway",
};

// Short, accurate one-line taglines shown next to each provider in pickers.
const PROVIDER_DESCRIPTIONS: Record<DriverId, string> = {
  openai: "GPT and o-series models via the Responses API.",
  chatgpt: "Use your ChatGPT Plan. Personal to you, with no API key.",
  "openai-codex": "Codex models with ChatGPT authentication.",
  openrouter: "One key for a large multi-vendor model catalog.",
  typesafe: "Calibrated Jev judgments via System One.",
  azure_openai: "OpenAI models deployed in your Azure resource.",
  openai_completions: "OpenAI-compatible Chat Completions endpoints.",
  anthropic: "Claude models with extended thinking.",
  gemini: "Google Gemini models with context caching.",
  bedrock: "Models hosted on Amazon Bedrock.",
  mai: "Microsoft MAI models via Azure AI Foundry.",
  fireworks: "Fast, low-cost inference for open models.",
  meta: "Muse Spark models via Meta's Responses API.",
  mistral: "Mistral Large, Medium and Codestral from La Plateforme.",
  cloudflare: "Many vendors plus Workers AI, billed to your Cloudflare account.",
  vercel: "Many vendors behind one gateway key, over Open Responses.",
};

interface ProviderIconProps {
  providerType: DriverId;
  size?: "sm" | "md" | "lg";
  className?: string;
  showBackground?: boolean;
}

const sizeMap = {
  sm: { icon: 16, container: "p-1.5" },
  md: { icon: 20, container: "p-2" },
  lg: { icon: 24, container: "p-2.5" },
};

export function ProviderIcon({
  providerType,
  size = "md",
  className,
  showBackground = true,
}: ProviderIconProps) {
  const IconComponent = PROVIDER_ICON_COMPONENTS[providerType];
  const label = PROVIDER_LABELS[providerType];
  const { icon: iconSize, container } = sizeMap[size];

  if (!IconComponent) {
    return (
      <div className={cn(showBackground && "bg-primary/10", container, className)}>
        <FacetProviderIcon className="text-primary" style={{ width: iconSize, height: iconSize }} />
      </div>
    );
  }

  return (
    <div className={cn(showBackground && "bg-primary/10", container, className)} title={label}>
      <IconComponent size={iconSize} />
    </div>
  );
}

export function getProviderLabel(providerType: DriverId): string {
  return PROVIDER_LABELS[providerType] || providerType;
}

export function getProviderDescription(providerType: DriverId): string {
  return PROVIDER_DESCRIPTIONS[providerType] || "";
}
