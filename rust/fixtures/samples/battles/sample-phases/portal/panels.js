// The finished script of the panels: one function per place, as every catalog has it.
const text = (element, value) => {
  element.textContent = value;
};

export const StatusPanel = (element) => ({
  show: (props) => text(element, `Sample phases: ${props}`),
  unmount: () => text(element, ""),
});
