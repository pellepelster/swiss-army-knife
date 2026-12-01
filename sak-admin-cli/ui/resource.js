// the row of a resource, the same in the list, on the page of a deployment, in a plan and in a run:
// the place of its led, its kind, its name and what is said of it

export function resourceRow(kind, name, detail) {
  const item = document.createElement('li');
  item.className = 'resource';
  const part = (className, said) => {
    const created = document.createElement('span');
    created.className = className;
    created.textContent = said;
    item.append(created);
    return created;
  };
  const mark = part('resource-state', '');
  mark.setAttribute('aria-hidden', 'true');
  part('resource-kind', kind);
  part('resource-name', name);
  part('resource-detail', detail);
  return { item, mark, part };
}
