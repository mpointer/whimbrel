import type { LeadInput } from "./leads";
import { language, leadByEmail, leadById, signToken, type Language } from "./preferences";

/** One email, sent through Resend's HTTP API. The sender must be on a domain verified in
 * the Resend account (futuremeanswered.com is). */
export interface Email {
  from: string;
  to: string;
  replyTo?: string;
  subject: string;
  text: string;
  html: string;
  headers?: Record<string, string>;
}

async function sendEmail(apiKey: string, email: Email, fetcher: typeof fetch): Promise<boolean> {
  try {
    const res = await fetcher("https://api.resend.com/emails", {
      method: "POST",
      headers: { authorization: `Bearer ${apiKey}`, "content-type": "application/json" },
      body: JSON.stringify({
        from: email.from,
        to: [email.to],
        ...(email.replyTo ? { reply_to: email.replyTo } : {}),
        subject: email.subject,
        text: email.text,
        html: email.html,
        ...(email.headers ? { headers: email.headers } : {}),
      }),
    });
    // Resend rejects a bad key before the request reaches the account's logs, so say why here.
    if (!res.ok) console.error(`email: Resend refused the send: ${res.status} ${await res.text()}`);
    return res.ok;
  } catch (err) {
    console.error(`email: send failed: ${err}`);
    return false;
  }
}

const escapeHtml = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** Personal download links: `?lead=` ties the download to the lead from any browser the
 * email is opened in. The id is the same random value the cookie holds. Only the next-day
 * note to leads from before #1426 still carries them; anyone can download without one. */
export function downloadLinks(origin: string, leadId: string) {
  const q = `?lead=${encodeURIComponent(leadId)}`;
  return { mac: `${origin}/api/download/mac${q}`, windows: `${origin}/api/download/windows${q}` };
}

/** Sent to the team on every registration, new or returning. */
export function leadAlertEmail(lead: LeadInput, isNew: boolean, country: string | null, from: string, to: string): Email {
  const rows: [string, string | null][] = [
    ["Name", lead.name],
    ["Email", lead.email],
    ["Company", lead.company],
    ["Role", lead.role],
    ["Team size", lead.teamSize],
    ["Platform", lead.platform === "mac" ? "Mac" : "Windows"],
    ["Product emails", lead.marketingOptIn ? "asked (confirmation sent)" : "no"],
    ["Country", country],
    ["UTM", [lead.utmSource, lead.utmMedium, lead.utmCampaign].filter(Boolean).join(" / ") || null],
    ["Referrer", lead.referrer],
    ["Landing page", lead.landingPage],
  ];
  const present = rows.filter((r): r is [string, string] => r[1] !== null && r[1] !== "");
  const who = lead.company ? `${lead.name} (${lead.company})` : lead.name;
  const subject = `${isNew ? "New" : "Returning"} Whimbrel lead: ${who}, ${lead.platform === "mac" ? "Mac" : "Windows"}`;
  const text = present.map(([k, v]) => `${k}: ${v}`).join("\n");
  const html = `<table style="font-family:-apple-system,'Segoe UI',sans-serif;font-size:14px;border-collapse:collapse">${present
    .map(([k, v]) => `<tr><td style="padding:4px 12px 4px 0;color:#6B5F4F">${k}</td><td style="padding:4px 0">${escapeHtml(v)}</td></tr>`)
    .join("")}</table>`;
  return { from, to, replyTo: lead.email, subject, text, html };
}

// ---- the one way mail leaves ------------------------------------------------------------
// Two kinds (design §2). Transactional and personal mail (download links, the follow-up,
// account and security mail, one-to-one notes) goes to anyone. Product mail
// (announcements, release news, newsletters) goes only to a lead whose answer is
// opted_in, and carries one-click unsubscribe. Every mail to a lead carries the "Manage
// email preferences" footer. Nothing else in the Worker calls Resend's send API.

export type MailKind = "transactional" | "product";
export type SendResult = { sent: true } | { sent: false; refused: "email_off" | "not_a_lead" | "opted_out" | "no_unsubscribe" | "resend_error" };

export interface MailEnv {
  DB: D1Database;
  RESEND_API_KEY?: string;
  EMAIL_TOKEN_SECRET?: string;
}

const FOOTER: Record<Language, string> = {
  en: "Manage email preferences",
  es: "Gestionar preferencias de correo",
  fr: "Gérer vos préférences de courriel",
  de: "E-Mail-Einstellungen verwalten",
};

export async function send(
  env: MailEnv,
  kind: MailKind,
  email: Email,
  opts: { leadId?: string; origin: string; nowMs: number },
  fetcher: typeof fetch,
): Promise<SendResult> {
  if (!env.RESEND_API_KEY) return { sent: false, refused: "email_off" };
  const lead = opts.leadId ? await leadById(env.DB, opts.leadId) : kind === "product" ? await leadByEmail(env.DB, email.to) : null;
  if (kind === "product") {
    if (!lead || lead.email !== email.to.trim().toLowerCase()) return { sent: false, refused: "not_a_lead" };
    if (lead.product_emails !== "opted_in") return { sent: false, refused: "opted_out" };
    if (!env.EMAIL_TOKEN_SECRET) return { sent: false, refused: "no_unsubscribe" };
  }
  let out = email;
  if (lead && env.EMAIL_TOKEN_SECRET) {
    const token = await signToken(env.EMAIL_TOKEN_SECRET, lead.id, opts.nowMs);
    const manage = `${opts.origin}/email/preferences/?t=${encodeURIComponent(token)}`;
    const label = FOOTER[language(lead.signup_language)];
    out = {
      ...out,
      text: `${out.text}\n\n--\n${label}: ${manage}`,
      html: out.html.replace(
        /<\/div><\/body><\/html>\s*$/,
        `<p style="font-size:12px;line-height:1.5;color:#6B5F4F;border-top:1px solid #E4D9C2;padding-top:12px;margin-top:28px"><a href="${escapeHtml(manage)}" style="color:#6B5F4F">${label}</a></p>\n</div></body></html>`,
      ),
    };
    if (kind === "product") {
      out.headers = {
        ...out.headers,
        "List-Unsubscribe": `<${opts.origin}/api/email/unsubscribe?t=${encodeURIComponent(token)}>`,
        "List-Unsubscribe-Post": "List-Unsubscribe=One-Click",
      };
    }
  }
  return (await sendEmail(env.RESEND_API_KEY, out, fetcher)) ? { sent: true } : { sent: false, refused: "resend_error" };
}
