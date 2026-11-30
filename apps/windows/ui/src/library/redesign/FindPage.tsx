// The Find page (redesign flag on): the words typed in the header and results from this PC on a time line. Enter in the header shows
// results and sends nothing anywhere. Questions are asked in Conversations (P1, one main Ask): the header's Ask goes there from this
// page too. (docs/ui-redesign/screens/ask.md)

import { useEffect, useMemo } from "react";
import { t, useL10n } from "../../l10n";
import { BetterTranscriptsCard } from "../../settings/BetterTranscriptsCard";
import { WButton, WNotice, WSegmented } from "../../system";
import { TopicPageOffer } from "../../topics/TopicChip";
import { hasFilter, NO_FILTER } from "../../today/redesign/homeModel";
import { FindResultsView } from "./FindResultsView";
import { countLabel, defaultOrder, effectiveQuery, filterInput, filtersOnLine, hasFindFilter, searchedAfterEdit, searchesAgain, type FindOpen } from "./findModel";
import { headerState, peekRequest, setFindCount, setFindShown, setHeaderFilter, setOrder, setSearched, takeRequest, useHeader } from "./findStore";
import { useFindResults } from "./useFind";
import "./find.css";

const NO_EVIDENCE: never[] = [];

export function FindPage({ hidden, onOpen }: { hidden: boolean; onOpen: (open: FindOpen) => void }) {
  const { locale } = useL10n();
  const header = useHeader();
  // What was searched and in which order live in the store: the page is drawn again each time the tab is shown.
  const { searched, order } = header;

  const fi = useMemo(() => filterInput(header.filter, header.filterAt || Date.now()), [header.filter, header.filterAt]);
  const query = effectiveQuery(searched, hasFindFilter(fi));
  const found = useFindResults(query, fi, order);

  // The header shows the chips and the count while this page is on screen.
  useEffect(() => {
    setFindShown(!hidden);
    return () => setFindShown(false);
  }, [hidden]);
  const count = countLabel(found.page);
  useEffect(() => setFindCount(hidden ? null : count), [count, hidden]);

  // An emptied field (cleared, or every word deleted) leaves no results for words no longer there; Enter on it shows the empty state.
  useEffect(() => {
    const now = headerState();
    setSearched(searchedAfterEdit(now.text, now.searched));
  }, [header.text]);

  // A search asked for from the header, from Home or from another tab. It runs at once.
  useEffect(() => {
    const request = peekRequest();
    if (!request) return;
    const words = header.text.trim();
    const next = words === "" && !hasFindFilter(fi) ? null : words;
    // The same words again are a new search too: what is stored may have changed since (new items, their meaning now read).
    const again = searchesAgain(next, headerState().searched);
    // New words open on the order their shape suggests (a question on best matches first); the same words again keep the picker's choice.
    if (next !== headerState().searched) setOrder(defaultOrder(next));
    setSearched(next);
    takeRequest();
    if (again) found.reload();
    // Keyed on the request: the words and filters are read as they are now.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [header.request]);

  const clearFilters = () => setHeaderFilter(NO_FILTER);
  const empty = query === null;
  const searching = found.loading && found.results.length === 0 && found.mentions.length === 0;
  const noResults = query !== null && !found.loading && !found.error && found.results.length === 0 && found.mentions.length === 0;
  const semanticMissing = found.page != null && !found.page.semanticAvailable && !!query;
  const ranks = useMemo(() => [{ value: "time" as const, label: t("By day") }, { value: "rank" as const, label: t("Best matches first") }], [locale]); // eslint-disable-line react-hooks/exhaustive-deps

  return (
    <div className="th-find-wrap" hidden={hidden}>
      <div className="th-find-main">
        <BetterTranscriptsCard />
        {query ? <TopicPageOffer text={query} /> : null}

        <div className="th-find-order">
          {query !== null ? (
            <WSegmented label={t("Order")} value={order} options={ranks} onChange={setOrder} />
          ) : null}
          {semanticMissing ? (
            <p className="th-find-small">{t("Meaning search needs the search model from Settings → Semantic search. Keyword results still show.")}</p>
          ) : null}
        </div>

        {found.error ? <WNotice tone="error">{found.error}</WNotice> : null}
        {searching ? (
          <p className="th-find-status" role="status">
            {t("Searching…")}
          </p>
        ) : null}
        {empty && !found.loading ? (
          <section className="th-find-empty" aria-label={t("Find")}>
            <p>{t("Ask about anything Whimbrel has captured, on this PC or your other devices.")}</p>
            <p className="th-find-small">{t("Find searches captures, meeting transcripts, slides, email and episodes in your work memory. Press Enter to see results.")}</p>
          </section>
        ) : null}
        {noResults ? (
          <section className="th-find-empty" aria-label={t("No results")}>
            <p role="status">{query ? t("No results for these words in your work memory.") : t("Nothing in your work memory matches these filters.")}</p>
            {hasFilter(header.filter) ? (
              <p className="th-find-small">
                {t("Filters on: {filters}.", { filters: filtersOnLine(header.filter) })}{" "}
                <button type="button" className="th-find-link" onClick={clearFilters}>
                  {t("Clear filters")}
                </button>
              </p>
            ) : null}
          </section>
        ) : null}

        <FindResultsView evidence={NO_EVIDENCE} selected={null} results={found.results} mentions={found.mentions} person={header.filter.person} grouped={order === "time"} onOpen={onOpen} />
        {found.more ? (
          <div className="th-find-more-row">
            <WButton onClick={found.loadMore} disabled={found.loadingMore} aria-busy={found.loadingMore}>
              {found.loadingMore ? t("Loading…") : t("Load more")}
            </WButton>
          </div>
        ) : null}
      </div>
    </div>
  );
}
