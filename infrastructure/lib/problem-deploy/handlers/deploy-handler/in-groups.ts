const GROUP_SIZE = 8;

/**
 * Runs `work` for every item, a few at a time, and returns the results in input order. A
 * Composite can have any number of targets: one by one they would not fit into one request, and
 * all at once they would exceed the request rates of the provider's APIs.
 */
export async function inGroups<Item, Result>(
  items: readonly Item[],
  work: (item: Item) => Promise<Result>,
): Promise<Result[]> {
  const results: Result[] = [];
  for (let start = 0; start < items.length; start += GROUP_SIZE)
    results.push(...(await Promise.all(items.slice(start, start + GROUP_SIZE).map(work))));
  return results;
}
