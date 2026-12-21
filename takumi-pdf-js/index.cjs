const takumi = require("takumi-js");

module.exports = { ...takumi, render: takumi.renderPdf, measure: takumi.measurePdf };
