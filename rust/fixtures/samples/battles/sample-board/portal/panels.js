// The finished script of the panels: one function per place, as every catalog has it.
const text = (element, value) => {
  element.textContent = value;
};

const panel = (name) => (element) => ({
  show: (props) => text(element, `${name}: ${props}`),
  unmount: () => text(element, ""),
});

export const RegistrationPanel = panel("Sample registration");
export const StatusPanel = panel("Sample status");
