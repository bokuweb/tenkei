const deps = process.env.MEASURE_PACKAGE === "1"
  ? { external: [/@tanstack\/oracles/, /\/npm\/dist\//] }
  : { inline: [/@tanstack\/oracles/] };

export default { test: { server: { deps } } };
