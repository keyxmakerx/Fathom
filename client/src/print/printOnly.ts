// Prints one part of the page: marks the body with a class for the print stylesheet to key on, prints, and takes
// the mark off afterwards. The stylesheet hides everything but that part (vault.css, docs.css).

export function printOnly(bodyClass: string): void {
  document.body.classList.add(bodyClass);
  const done = () => {
    document.body.classList.remove(bodyClass);
    window.removeEventListener('afterprint', done);
  };
  window.addEventListener('afterprint', done);
  window.print();
}
