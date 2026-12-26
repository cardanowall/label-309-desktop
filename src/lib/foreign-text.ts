// Text that somebody else wrote, made fit to be shown beside what the app itself says.
//
// A character that has no look of its own can turn the text around, or hide a part of it:
// "invoice\u202Efdp.exe" is read as "invoiceexe.pdf". Each of them is shown by its number.
// The two that join letters and pictures stay, as names in Persian or with an emoji need
// them, and they hide nothing.

const UNSEEN = /(?![\u200C\u200D])[\p{Cc}\p{Cf}\p{Zl}\p{Zp}\u115F\u1160\u3164\uFFA0]/gu;

export function withUnseenShown(text: string): string {
  return text.replace(
    UNSEEN,
    (one) => `[U+${one.codePointAt(0)!.toString(16).toUpperCase().padStart(4, '0')}]`,
  );
}
