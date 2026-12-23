/**
 * The way up from a view or a page, always first and always quiet, named for where it goes: it
 * is never the thing the view is for.
 */
export function BackLink({ to, onBack }: { to: string; onBack: () => void }) {
  return (
    <button type="button" className="link back" onClick={onBack}>
      ← {to}
    </button>
  );
}
