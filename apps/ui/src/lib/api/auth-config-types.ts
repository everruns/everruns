// What the sign-in pages may offer (`GET /v1/platform/auth/config`).
export type AuthMode = "none" | "admin" | "full" | "external";

export interface AuthConfigResponse {
  mode: AuthMode;
  /** Trusted configured origin hosting the login page. */
  login_origin?: string;
  password_auth_enabled: boolean;
  oauth_providers: string[];
  /** Button name for the `oidc` provider, when one is configured. */
  oidc_name?: string;
  signup_enabled: boolean;
  /** True when email signup ends at a "check your email" confirmation. */
  signup_email_confirm?: boolean;
  /** Bot-mitigation challenge for abuse-prone auth forms, when configured. */
  captcha?: AuthCaptchaConfig;
}

export interface AuthCaptchaConfig {
  provider: string;
  site_key: string;
}
