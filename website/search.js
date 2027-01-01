const query = document.querySelector('#query');
const feature = document.querySelector('#feature');
const rows = Array.from(document.querySelectorAll('tbody tr'));
const normalize = value => value.toLowerCase().replace(/[^a-z0-9+]/g, '');

const experimental = document.querySelector('#experimental');
const profiles = Array.from(experimental.querySelectorAll('li'));

function filterDevices() {
  const term = normalize(query.value);
  let count = 0;
  for (const row of rows) {
    const matches = normalize(row.dataset.model).includes(term);
    const works = !feature.value || row.cells[feature.value].classList.contains('works');
    row.hidden = !(matches && works);
    if (!row.hidden) count++;
  }
  // A feature filter requires positive test evidence.
  let candidates = 0;
  for (const item of profiles) {
    item.hidden = !!feature.value || !normalize(item.textContent).includes(term);
    if (!item.hidden) candidates++;
  }
  experimental.hidden = candidates === 0;
  document.querySelector('.results').hidden = count === 0 && candidates > 0;
  count += candidates;
  document.querySelector('#count').textContent = count + (count === 1 ? ' result' : ' results');
  document.querySelector('#empty').hidden = count > 0;
}

query.addEventListener('input', filterDevices);
feature.addEventListener('change', filterDevices);
document.querySelector('#clear').addEventListener('click', () => {
  query.value = '';
  feature.value = '';
  filterDevices();
  query.focus();
});
document.querySelector('#filters').hidden = false;
filterDevices();
